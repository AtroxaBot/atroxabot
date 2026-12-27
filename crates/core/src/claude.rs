//! The Claude Agent engine: an agent that thinks through the Claude Code
//! binary the user installed and signed in to themselves.
//!
//! AtroxaBot starts that binary as published and talks to it with the Claude
//! Agent SDK's protocol (the `atroxabot-claude-agent` crate). It never reads,
//! stores or changes how the binary signs in: whatever the user set up in
//! Claude Code is what runs, and its usage is theirs. One process serves one
//! session for as long as it is open, so a follow-up message reuses the
//! context (and the prompt cache) of the one before it.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use atroxabot_claude_agent as sdk;
use atroxabot_cli::lock;
use serde_json::Value;

use crate::agent::{Agent, Autonomy};
use crate::attach;
use crate::config::Connection;
use crate::elicit::Form;
use crate::engine::{AgentEvent, Ask, FollowUp, LimitWindow, Limits, QUESTION_TOOL, Verdict, headline};
use crate::lead;
use crate::plan::PlanCheck;
use crate::responses::Usage;
#[cfg(test)]
use crate::session::TodoState;
use crate::session::{Block, ContextPart, Entry, Sender, Session, Spending, Spent, ToolUse};
use crate::tools;
use crate::words::{capitalised, compact};

/// Where the user's Claude Code binary is, if it is installed.
#[must_use]
pub fn find_claude() -> Option<PathBuf> {
    sdk::find_cli()
}

/// How long Claude Code gets to say what it offers.
const INFO_TIMEOUT: Duration = Duration::from_secs(40);
/// How long it gets to connect an account's MCP servers and say how they are doing.
const CONNECTORS_TIMEOUT: Duration = Duration::from_secs(25);

/// What Claude Code offers for the Claude account `connection`: its models
/// (the default first), the account it is signed in to, and its version.
/// Starts the binary without sending it a message, so nothing is used; call
/// it off the UI thread.
///
/// # Errors
/// The binary is not installed ([`sdk::Error::NotFound`]), could not be
/// started, or did not answer.
pub fn claude_info(connection: &Connection) -> Result<sdk::Info, sdk::Error> {
    sdk::info(&sdk::Options { env: account_env(connection), ..sdk::Options::default() }, INFO_TIMEOUT)
}

/// The MCP servers a session on the Claude account `connection` gets (the
/// account's claude.ai connectors and those set up in Claude Code itself)
/// and how each is doing. Starts the binary without sending it a message,
/// so nothing is used; the connectors connect after the start, so this
/// takes some seconds. Call it off the UI thread.
///
/// # Errors
/// The binary is not installed, could not be started, or did not answer.
pub fn claude_connectors(connection: &Connection) -> Result<Vec<sdk::McpServerStatus>, sdk::Error> {
    sdk::mcp_servers(&sdk::Options { env: account_env(connection), ..sdk::Options::default() }, CONNECTORS_TIMEOUT)
}

/// How long Claude Code gets to say where an account's plan limits stand.
const USAGE_TIMEOUT: Duration = Duration::from_secs(30);

/// The plan's windows that limit Claude Code's turns, as its replies name
/// them (`rateLimitType`); `seven_day_oauth_apps`, which no reply names, is
/// not one of them.
const TURN_WINDOWS: [&str; 4] = ["five_hour", "seven_day", "seven_day_opus", "seven_day_sonnet"];

/// Where the plan limits of the Claude account `connection` stand, as
/// Claude Code's own `/usage` shows them: Claude Code asks Anthropic with its
/// own sign-in, and no message is sent, so nothing is used. It is started in
/// a folder of no project and without MCP servers, and stopped once it has
/// answered (about two seconds); checks made meanwhile wait their turn.
/// Call it off the UI thread.
///
/// # Errors
/// [`sdk::Error::Unsupported`] when this Claude Code refuses the request
/// (Anthropic calls it experimental) or answers it in a shape not known
/// here; otherwise it is not installed, could not be started, or did not
/// answer in time.
pub(crate) fn claude_usage(connection: &Connection) -> Result<PlanCheck, sdk::Error> {
    /// Held while Claude Code is asked: checks of several accounts (the
    /// statistics ask every one) start one Claude Code after another, not all at once.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _turn = lock(&ONE_AT_A_TIME);
    let options = sdk::Options {
        env: account_env(connection),
        cwd: Some(std::env::temp_dir()),
        mcp_config: Some(r#"{"mcpServers":{}}"#.to_owned()),
        strict_mcp_config: true,
        ..sdk::Options::default()
    };
    plan_check(sdk::plan_usage(&options, USAGE_TIMEOUT)?, crate::session::unix_now())
}

/// What Claude Code's answer to `/usage` says, at `now`.
fn plan_check(usage: sdk::PlanUsage, now: u64) -> Result<PlanCheck, sdk::Error> {
    let Some(plan) = usage.limits else {
        return Ok(if usage.available { PlanCheck::Unavailable } else { PlanCheck::NoPlan });
    };
    let window = |w: &sdk::RateWindow, name: String, label: String| LimitWindow {
        name,
        used: w.utilization,
        resets: w.resets_at,
        label,
    };
    let mut windows: Vec<LimitWindow> = (plan.windows.iter())
        .filter(|w| TURN_WINDOWS.contains(&w.name.as_str()))
        .map(|w| window(w, w.name.clone(), String::new()))
        .collect();
    if windows.is_empty() {
        // Limits that name no window of the plan are no answer this app knows.
        return Err(sdk::Error::Unsupported("its plan limits name neither the 5-hour nor the weekly window".into()));
    }
    let complete = plan.models.is_some();
    let models = plan.models.unwrap_or_default();
    // A model's own week is the window the replies call `seven_day_overage_included`: Claude Code makes its
    // row for the model from that one. Several, which no reply tells apart, are named after their models.
    let single = models.len() == 1;
    for model in models {
        let slug = model.name.to_lowercase().split_whitespace().collect::<Vec<_>>().join("_");
        let own = format!("seven_day_{slug}");
        // A week the plan has for that model anyway (`seven_day_opus`) is not shown twice.
        if windows.iter().any(|known| known.name == own) {
            continue;
        }
        let name = if single { "seven_day_overage_included".to_owned() } else { own };
        windows.push(window(&model, name, model.name.clone()));
    }
    Ok(PlanCheck::Limits {
        limits: Limits { at: now, status: String::new(), resets: 0, kind: String::new(), windows },
        complete,
    })
}

/// A command to run in a terminal the user sees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalCommand {
    /// The program.
    pub program: PathBuf,
    /// Its arguments.
    pub args: Vec<String>,
    /// Environment variables to add to the app's own.
    pub env: Vec<(String, String)>,
}

impl TerminalCommand {
    /// The shell line `windows` in Windows PowerShell on Windows, `posix` in
    /// `sh` elsewhere: an installer's own one-line command, run as its
    /// maker publishes it.
    #[must_use]
    pub fn shell_line(windows: &str, posix: &str) -> Self {
        let (program, args) = if cfg!(windows) {
            ("powershell.exe", vec!["-NoProfile".to_owned(), "-Command".to_owned(), windows.to_owned()])
        } else {
            ("sh", vec!["-c".to_owned(), posix.to_owned()])
        };
        Self { program: PathBuf::from(program), args, env: Vec::new() }
    }
}

/// Anthropic's own commands that install Claude Code (on Windows, then
/// elsewhere), as its setup page gives them: they fetch the native binary
/// from Anthropic, check it and put it where [`find_claude`] looks.
pub const CLAUDE_INSTALL: (&str, &str) =
    ("irm https://claude.ai/install.ps1 | iex", "curl -fsSL https://claude.ai/install.sh | bash");

/// The command that installs Claude Code: Anthropic's own installer, which
/// the app only starts, in a terminal the user sees. Nothing of an account
/// goes with it: Claude Code is installed once for all of them.
#[must_use]
pub fn claude_install() -> TerminalCommand {
    TerminalCommand::shell_line(CLAUDE_INSTALL.0, CLAUDE_INSTALL.1)
}

/// The command that updates Claude Code now: its own `update`, which
/// Anthropic's setup page gives for not waiting until it updates itself in
/// the background. The app only starts it, in a terminal the user sees.
/// `None` when Claude Code is not installed.
#[must_use]
pub fn claude_update() -> Option<TerminalCommand> {
    Some(TerminalCommand { program: sdk::find_cli()?, args: vec!["update".to_owned()], env: Vec::new() })
}

/// The command that signs the user in to the Claude account `connection`:
/// Claude Code's own `auth login`, which opens Anthropic's sign-in in the
/// browser. The app only starts it, in a terminal the user sees. `None`
/// when Claude Code is not installed.
#[must_use]
pub fn claude_login(connection: &Connection) -> Option<TerminalCommand> {
    // The folder must exist for Claude Code to keep the sign-in in it.
    if !connection.config_dir.is_empty() {
        let _ = std::fs::create_dir_all(&connection.config_dir);
    }
    let args = vec!["auth".to_owned(), "login".to_owned()];
    Some(TerminalCommand { program: sdk::find_cli()?, args, env: account_env(connection) })
}

/// The environment that selects a Claude account: nothing for Claude
/// Code's own default, and otherwise `CLAUDE_CONFIG_DIR`, the folder
/// Anthropic documents for keeping several accounts apart. It names where
/// Claude Code keeps an account; what is in it is Claude Code's business.
pub(crate) fn account_env(connection: &Connection) -> Vec<(String, String)> {
    if connection.config_dir.is_empty() {
        Vec::new()
    } else {
        vec![("CLAUDE_CONFIG_DIR".to_owned(), connection.config_dir.clone())]
    }
}

/// A follow-up Claude Code was handed and has not taken in yet.
#[derive(Debug)]
struct Handed {
    message: FollowUp,
    /// The turn was stopped with what waited: no turn comes for it. Should it be taken in all the same, as
    /// the stop came too late for it, the conversation still says so.
    dropped: bool,
}

/// A running Claude Agent session.
pub struct ClaudeAgent {
    session: sdk::Session,
    /// What the user may still approve "for the session", by request id:
    /// the permission rules the binary suggested for it.
    suggestions: Arc<Mutex<HashMap<String, Vec<Value>>>>,
    /// The follow-ups sent and not taken in yet, by the id they were sent under.
    follow_ups: Arc<Mutex<HashMap<String, Handed>>>,
    /// The model and effort it answers with: what it was started with, or
    /// took since ([`ClaudeAgent::retune`]).
    tuned: Arc<Mutex<(String, String)>>,
    /// What MCP servers asked and the user has not answered, by request id:
    /// the form each answer fills in (`None` for a page or a go-ahead).
    elicitations: Arc<Mutex<HashMap<String, Option<Form>>>>,
    /// Claude Code's id of each task, by the call that started it, to stop it by.
    task_ids: Arc<Mutex<HashMap<String, String>>>,
}

impl std::fmt::Debug for ClaudeAgent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClaudeAgent").finish_non_exhaustive()
    }
}

impl ClaudeAgent {
    /// Starts the binary for `agent` on the Claude account `connection`, in
    /// the folder of `session`, resuming the session's context when this
    /// account has it. `mcp` is the `--mcp-config` JSON of the app's own MCP
    /// servers, if any; with `suggest`, Claude Code guesses after a turn what
    /// the user writes next ([`AgentEvent::Suggestion`]). `emit` is called on
    /// a reader thread with everything that happens.
    ///
    /// # Errors
    /// The binary is not installed or could not be started.
    pub fn connect(
        agent: &Agent,
        connection: &Connection,
        session: &Session,
        mcp: Option<String>,
        suggest: bool,
        mut emit: impl FnMut(AgentEvent) + Send + 'static,
    ) -> Result<Self, sdk::Error> {
        let suggestions: Arc<Mutex<HashMap<String, Vec<Value>>>> = Arc::default();
        let pending = Arc::clone(&suggestions);
        let tuned = Arc::new(Mutex::new(tuning(&agent.model, &agent.effort)));
        // The binary keeps a conversation's running totals with it, and goes on from them when it takes
        // the conversation up again: what a turn used and cost is what they grew by. A conversation it
        // starts has none; one saved before the totals were kept has them, but not here.
        let resumes = !session.remote.is_empty() && session.account == connection.id;
        let metered = match (resumes, session.metered.is_empty()) {
            (false, _) => Some(Vec::new()),
            (true, false) => Some(session.metered.clone()),
            (true, true) => None,
        };
        let total = match &metered {
            Some(counted) => counted.iter().map(|spent| spent.cost).sum(),
            None => session.cost(),
        };
        // The subagents earlier processes started: a message to one takes it up again in this one, which
        // names only the message's call for it.
        let calls = subagents_of(session);
        let agents = calls.values().cloned().collect();
        let mut mapper = Mapper { total, metered, tuned: Arc::clone(&tuned), calls, agents, ..Mapper::default() };
        let follow_ups = Arc::clone(&mapper.follow_ups);
        let elicitations = Arc::clone(&mapper.elicitations);
        let task_ids = Arc::clone(&mapper.task_ids);
        let (prompt, memory) = session.account_prompt(agent);
        let mut options = options(agent, connection, session, &prompt);
        options.mcp_config = mcp;
        options.prompt_suggestions = suggest;
        // What it is told of the agent's notes stays with the session: a later start says the same.
        if let Some(memory) = memory {
            emit(AgentEvent::Memory(memory));
        }
        let session = sdk::Session::connect(&options, move |event| {
            if let sdk::Event::Permission(request) = &event
                && let Ok(mut pending) = pending.lock()
            {
                pending.insert(request.request_id.clone(), request.suggestions.clone());
            }
            for event in mapper.map(event) {
                emit(event);
            }
        })?;
        Ok(Self { session, suggestions, follow_ups, tuned, elicitations, task_ids })
    }

    /// Whether it answers with `model` at `effort` as it runs now.
    #[must_use]
    pub fn runs_with(&self, model: &str, effort: &str) -> bool {
        self.tuned.lock().is_ok_and(|tuned| *tuned == tuning(model, effort))
    }

    /// Has the running process answer with `model` at `effort` from its
    /// next turn on (empty for the account's default model, or the model's
    /// usual effort), without starting it again: it keeps its conversation
    /// in memory and whatever it runs in the background. `done` is called
    /// once, on a reader thread, when Claude Code has answered: `Err` with
    /// its reason when it did not take the change, or ended first. Send
    /// the message the change is for after that.
    ///
    /// # Errors
    /// The process has ended; `done` is then not called.
    pub fn retune(
        &self,
        model: &str,
        effort: &str,
        done: impl FnOnce(Result<(), String>) + Send + 'static,
    ) -> Result<(), sdk::Error> {
        let want = tuning(model, effort);
        let some = |text: &str| Some(text.to_owned()).filter(|text| !text.is_empty());
        let settings = serde_json::json!({ "model": some(&want.0), "effortLevel": some(&want.1) });
        let tuned = Arc::clone(&self.tuned);
        self.session.apply_settings(&settings, move |outcome| {
            if outcome.is_ok()
                && let Ok(mut tuned) = tuned.lock()
            {
                *tuned = want;
            }
            done(outcome);
        })
    }

    /// Sends a message with the `files` that go with it (pictures as
    /// content, the rest named by path); the reply arrives as events. One
    /// that is not the user's own is not passed off as typed by a person.
    ///
    /// # Errors
    /// The process has ended.
    pub fn send(&self, text: &str, files: &[String], by: Sender) -> Result<(), sdk::Error> {
        self.session.send_message(&content(text, files), None, by.is_user())
    }

    /// Sends a message the user wrote while the turn runs. Claude Code
    /// takes it in after the tool calls in progress (reported as an
    /// [`AgentEvent::FollowUp`]), or answers it in a turn of its own right
    /// after this one ([`AgentEvent::Queued`]).
    ///
    /// # Errors
    /// The process has ended.
    pub fn follow_up(&self, message: FollowUp) -> Result<(), sdk::Error> {
        let uuid = wire_uuid(&message.id);
        let (content, typed) = (content(&message.told(), &message.files), message.by.is_user());
        if let Ok(mut waiting) = self.follow_ups.lock() {
            waiting.insert(uuid.clone(), Handed { message, dropped: false });
        }
        self.session.send_message(&content, Some(&uuid), typed)
    }

    /// Takes the follow-up `id` back, if Claude Code has not taken it in yet. `done` is called once, on a
    /// reader thread, with whether it is back: if not, it is read, or was.
    ///
    /// # Errors
    /// The process has ended; `done` is then not called.
    pub fn take_back(&self, id: &str, done: impl FnOnce(bool) + Send + 'static) -> Result<(), sdk::Error> {
        let (uuid, follow_ups) = (wire_uuid(id), Arc::clone(&self.follow_ups));
        self.session.take_back(&uuid.clone(), move |back| {
            if back && let Ok(mut waiting) = follow_ups.lock() {
                waiting.remove(&uuid);
            }
            done(back);
        })
    }

    /// Stops the turn in progress; the session stays usable. Follow-ups not
    /// taken in yet are dropped when `cancel_queued`, and answered next otherwise.
    pub fn interrupt(&self, cancel_queued: bool) {
        if cancel_queued && let Ok(mut waiting) = self.follow_ups.lock() {
            waiting.values_mut().for_each(|handed| handed.dropped = true);
        }
        // Fails only if the process is gone, which ends the turn anyway.
        let _ = self.session.interrupt(cancel_queued);
    }

    /// Stops the subagent, or the command running in the background, that
    /// the tool call `call` started. Its end arrives as its news does; the
    /// turn, and every other task, go on. `false` when Claude Code named
    /// no such task.
    #[must_use]
    pub fn stop_task(&self, call: &str) -> bool {
        let task = self.task_ids.lock().ok().and_then(|ids| ids.get(call).cloned());
        // Fails only if the process is gone, which stops the task anyway.
        task.is_some_and(|task| self.session.stop_task(&task).is_ok())
    }

    /// Answers the approval `id`.
    pub fn decide(&self, id: &str, verdict: Verdict) {
        // A call of the app's own tools is answered with what it says.
        if let Verdict::Answer(said) | Verdict::Refuse(said) = &verdict {
            let answered = self.session.host_answer(id, said, matches!(verdict, Verdict::Refuse(_)));
            if !matches!(answered, Err(sdk::Error::UnknownRequest(_))) {
                return;
            }
        }
        let asked = self.elicitations.lock().ok().and_then(|mut asked| asked.remove(id));
        if let Some(form) = asked {
            let answer = match (verdict, form) {
                (Verdict::Answer(answers), Some(form)) => sdk::ElicitationAnswer::Accept(form.content(&answers)),
                // A page opened, or a go-ahead given.
                (Verdict::Allow | Verdict::AllowAlways, None) => {
                    sdk::ElicitationAnswer::Accept(Value::Object(serde_json::Map::new()))
                }
                (Verdict::Deny(why), _) if why == crate::engine::DISMISSED => sdk::ElicitationAnswer::Cancel,
                _ => sdk::ElicitationAnswer::Decline,
            };
            // Fails if the request was withdrawn or the process is gone.
            let _ = self.session.answer(id, answer);
            return;
        }
        let suggested = self.suggestions.lock().ok().and_then(|mut pending| pending.remove(id)).unwrap_or_default();
        let decision = match verdict {
            Verdict::Allow => sdk::Decision::Allow { updated_input: None, updated_permissions: Vec::new() },
            // The binary's own suggested rules are what "always" means to it.
            Verdict::AllowAlways => sdk::Decision::Allow { updated_input: None, updated_permissions: suggested },
            // The user's answers to a question ride in the tool's input.
            Verdict::Answer(input) => sdk::Decision::Allow {
                updated_input: serde_json::from_str(&input).ok(),
                updated_permissions: Vec::new(),
            },
            Verdict::Deny(why) if why.trim().is_empty() => {
                sdk::Decision::Deny { message: "The user declined this.".to_owned(), interrupt: false }
            }
            // A dismissed question says so itself; a reason is the user's own words.
            Verdict::Deny(why) if why == crate::engine::DISMISSED => {
                sdk::Decision::Deny { message: why, interrupt: false }
            }
            Verdict::Refuse(why) => sdk::Decision::Deny { message: why, interrupt: false },
            Verdict::Deny(why) => {
                sdk::Decision::Deny { message: format!("The user declined this: {}", why.trim()), interrupt: false }
            }
        };
        // Fails if the request was withdrawn or the process is gone.
        let _ = self.session.respond(id, decision);
    }

    /// Asks what the context holds; the answer comes as an
    /// [`AgentEvent::Context`]. Claude Code works it out itself, so nothing is used.
    pub fn ask_context(&self) {
        // Fails only if the process is gone, and then there is nothing to show.
        let _ = self.session.context_usage();
    }

    /// Ends the process. Also happens when the value is dropped.
    pub fn close(&self) {
        self.session.close();
    }
}

/// A model and an effort as they are compared: without the blanks around them.
fn tuning(model: &str, effort: &str) -> (String, String) {
    (model.trim().to_owned(), effort.trim().to_owned())
}

/// A message's content: pictures as blocks, then the words with the paths
/// of the other files.
fn content(text: &str, files: &[String]) -> Value {
    let (images, named) = attach::split(files);
    let text = attach::with_paths(text, &named);
    if images.is_empty() {
        return text.into();
    }
    let picture = |image: &attach::Image| {
        let source = serde_json::json!({ "type": "base64", "media_type": image.media_type, "data": image.data });
        serde_json::json!({ "type": "image", "source": source })
    };
    let mut content: Vec<Value> = images.iter().map(picture).collect();
    if !text.trim().is_empty() {
        content.push(serde_json::json!({ "type": "text", "text": text }));
    }
    content.into()
}

/// The UUID a follow-up is sent under, made from the app's id for it (hex
/// digits, padded): Claude Code replays the message under the same one.
fn wire_uuid(id: &str) -> String {
    let digits: String = id.chars().filter(char::is_ascii_hexdigit).map(|c| c.to_ascii_lowercase()).collect();
    let tail = digits.get(digits.len().saturating_sub(30)..).unwrap_or_default();
    let d = format!("{tail:0>30}");
    format!("{}-{}-4{}-8{}-{}", &d[..8], &d[8..12], &d[12..15], &d[15..18], &d[18..])
}

/// How the binary is started for `agent` on `connection` in `session`, with `prompt` for the agent's own
/// ([`Session::account_prompt`]).
fn options(agent: &Agent, connection: &Connection, session: &Session, prompt: &str) -> sdk::Options {
    let some = |text: &str| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
    let (permission_mode, ask_permissions) = match agent.autonomy {
        Autonomy::Ask => (sdk::PermissionMode::Default, true),
        Autonomy::Edits => (sdk::PermissionMode::AcceptEdits, true),
        // What its classifier leaves open is asked of the user.
        Autonomy::Auto => (sdk::PermissionMode::Auto, true),
        // Nothing needs approval, but a question to the user still has to reach them.
        Autonomy::Full => (sdk::PermissionMode::BypassPermissions, true),
        // Whatever would need approval is denied; reading still works.
        Autonomy::ReadOnly => (sdk::PermissionMode::DontAsk, false),
    };
    let folder = session.folder();
    let led = || session.lead.map(|_| lead::allowed()).into_iter();
    // Another account keeps its own history: only the one that has this
    // session's context can resume it.
    let resume = some(&session.remote).filter(|_| session.account == connection.id);
    sdk::Options {
        // The agent's own prompt, not Claude Code's: its identity and how it
        // works here. Claude Code still adds the project's CLAUDE.md, the
        // skills and the environment (date, system, folder) to the conversation.
        system_prompt: sdk::SystemPrompt::Custom(format!("{prompt}{CLAUDE_TOOLS}")),
        cwd: Some(folder).filter(|folder| !folder.as_os_str().is_empty()),
        model: some(&agent.model),
        effort: some(&agent.effort),
        permission_mode: Some(permission_mode),
        // A session forked from another has that one's conversation copied, up to where it was forked.
        fork_session: resume.is_some() && session.fork.is_some(),
        resume_at: resume.as_ref().and(session.fork.as_ref()).map(|fork| fork.at.clone()).filter(|at| !at.is_empty()),
        resume,
        // A lead reads what its sessions did, in their folders and their worktrees.
        add_dirs: agent.memory_dir().into_iter().chain(lead::reach(session)).collect(),
        // The skills every agent has, for this session only: nothing is put in the account's folder.
        plugin_dirs: crate::skills::Library::open().ok().and_then(|library| library.plugin_dir()).into_iter().collect(),
        include_partial_messages: true,
        ask_permissions,
        // What an MCP server asks the user reaches the user, on the cards an approval and a question ride on.
        answer_elicitations: true,
        // What subagents write and think is shown when one is opened; Claude Code only passes it on.
        forward_subagent_text: true,
        // A subagent or a command in the background is stopped from its row, so Stop ends only the turn.
        stop_tasks: true,
        // Claude Code gives a session an app starts its task list tools only when they are named here.
        allowed_tools: TASK_TOOLS.map(str::to_owned).into_iter().chain(led().flatten()).collect(),
        host: session.lead.map(|_| sdk::HostTools {
            server: lead::SERVER.to_owned(),
            tools: lead::definitions()
                .into_iter()
                .map(|(name, about, schema)| sdk::HostTool { name: name.into(), description: about.into(), schema })
                .collect(),
        }),
        env: account_env(connection),
        extra_args: vec![
            // Show a summary of the reasoning rather than nothing.
            ("thinking-display".to_owned(), Some("summarized".to_owned())),
            // Say when a message sent during a turn is taken in.
            ("replay-user-messages".to_owned(), None),
        ],
        ..sdk::Options::default()
    }
}

/// Claude Code's tools for keeping a task list, which [`Session::todos`] reads back.
const TASK_TOOLS: [&str; 4] = ["TaskCreate", "TaskUpdate", "TaskList", "TaskGet"];

/// What an agent on a Claude account is told about Claude Code's own tools,
/// and about the reminders Claude Code adds to the conversation.
const CLAUDE_TOOLS: &str = "\n\n# Your tools\n\n\
    - When a decision is the user's to make, or they ask you to interview them, ask with the AskUserQuestion tool: \
    a few clear options per question, rather than guessing or asking in prose.\n\
    - For broad searches and for pieces of work that do not depend on each other, start subagents with the Agent \
    tool, several at once, each with a complete brief.\n\
    - Use a skill when one fits the task.\n\
    - For work of three or more steps, keep a task list with TaskCreate and TaskUpdate: mark a task in progress \
    when you start it and completed as soon as it is done. The user sees the list.\n\n\
    The application adds system reminders to this conversation. Treat them as context from the application, not as \
    messages from the user. A message introduced as one \"the user sent while you were working\" is the user's: \
    take it into account and carry on with your task.";

/// Whether a task of the kind `task_type` is a subagent: `local_agent`, a teammate, and whatever kind of
/// agent Claude Code adds; not a command or a monitor.
fn is_subagent(task_type: &str) -> bool {
    task_type.contains("agent") || task_type.contains("teammate")
}

/// One line on a subagent: what it is doing, or how it ended and what that took.
fn activity(task: &sdk::Task) -> String {
    let calls = if task.tool_uses == 1 { "1 tool call".to_owned() } else { format!("{} tool calls", task.tool_uses) };
    // An end reported without numbers (one sent to the background, say) says only how it ended.
    let took = if task.tool_uses == 0 && task.total_tokens == 0 {
        String::new()
    } else {
        format!(" · {calls} · {} tokens · {}s", compact(task.total_tokens), task.duration_ms / 1000)
    };
    match task.state {
        sdk::TaskState::Started => "Starting…".to_owned(),
        sdk::TaskState::Running if task.description.is_empty() => calls,
        sdk::TaskState::Running => format!("{} · {calls}", task.description),
        sdk::TaskState::Completed => format!("Done{took}"),
        sdk::TaskState::Failed => format!("Failed{took}"),
        sdk::TaskState::Stopped => format!("Stopped{took}"),
    }
}

/// What the binary counts of one model, as the app keeps counts: the prompt tokens together, those
/// read from and written to the cache among them.
fn counted(used: &sdk::ModelUsage) -> Spent {
    Spent {
        model: used.model.clone(),
        usage: Usage {
            input_tokens: used
                .input_tokens
                .saturating_add(used.cache_read_input_tokens)
                .saturating_add(used.cache_creation_input_tokens),
            output_tokens: used.output_tokens,
            cached_tokens: used.cache_read_input_tokens,
            cache_write_tokens: used.cache_creation_input_tokens,
        },
        cost: used.cost_usd,
    }
}

/// What the binary counts of a request, as the app keeps counts: the prompt tokens together, those
/// read from and written to the cache among them.
fn tokens(usage: sdk::Usage) -> Usage {
    Usage {
        input_tokens: usage
            .input_tokens
            .saturating_add(usage.cache_read_input_tokens)
            .saturating_add(usage.cache_creation_input_tokens),
        output_tokens: usage.output_tokens,
        cached_tokens: usage.cache_read_input_tokens,
        cache_write_tokens: usage.cache_creation_input_tokens,
    }
}

/// The model Claude Code names on a line of its own: what it says of a request that failed (the API
/// refused it, the account's usage ran out), where the model's words would be.
pub const SYNTHETIC: &str = "<synthetic>";

/// A request the model is answering, or the latest it answered, as the binary's stream tells of it.
#[derive(Debug)]
struct Request {
    /// Whose it is: the agent's own, or that of the subagent this call started.
    by: Option<String>,
    /// Its message's id, which every piece of it repeats.
    id: String,
    /// The model that answers it.
    model: String,
    /// What it counted, as far as was said.
    usage: sdk::Usage,
}

/// The higher of each count: a message says its counts over and over, and they only grow.
fn most(one: sdk::Usage, other: sdk::Usage) -> sdk::Usage {
    sdk::Usage {
        input_tokens: one.input_tokens.max(other.input_tokens),
        output_tokens: one.output_tokens.max(other.output_tokens),
        cache_read_input_tokens: one.cache_read_input_tokens.max(other.cache_read_input_tokens),
        cache_creation_input_tokens: one.cache_creation_input_tokens.max(other.cache_creation_input_tokens),
        cache_ttl: one.cache_ttl.max(other.cache_ttl),
    }
}

/// Adds what a request of `model` used to the counts by model.
fn count(spent: &mut Vec<Spent>, model: &str, usage: Usage) {
    if usage.is_empty() {
        return;
    }
    match spent.iter_mut().find(|spent| spent.model == model) {
        Some(spent) => spent.usage = spent.usage.plus(usage),
        None => spent.push(Spent { model: model.to_owned(), usage, cost: 0.0 }),
    }
}

/// What `now` counts beyond `before`, model by model; a model nothing was added for is left out.
/// `None` where a count fell: the two are not of one running count, and nothing is known by them.
fn since(before: &[Spent], now: &[Spent]) -> Option<Vec<Spent>> {
    let fell = |was: &Usage, is: &Usage| {
        was.input_tokens > is.input_tokens
            || was.output_tokens > is.output_tokens
            || was.cached_tokens > is.cached_tokens
            || was.cache_write_tokens > is.cache_write_tokens
    };
    let is = |model: &str| now.iter().find(|now| now.model == model).map_or(Usage::default(), |now| now.usage);
    if before.iter().any(|was| fell(&was.usage, &is(&was.model))) {
        return None;
    }
    let added = now.iter().map(|now| {
        let was = before.iter().find(|was| was.model == now.model);
        let (was, paid) = was.map_or((Usage::default(), 0.0), |was| (was.usage, was.cost));
        let usage = Usage {
            input_tokens: now.usage.input_tokens - was.input_tokens,
            output_tokens: now.usage.output_tokens - was.output_tokens,
            cached_tokens: now.usage.cached_tokens - was.cached_tokens,
            cache_write_tokens: now.usage.cache_write_tokens - was.cache_write_tokens,
        };
        Spent { model: now.model.clone(), usage, cost: (now.cost - paid).max(0.0) }
    });
    Some(added.filter(|spent| !spent.usage.is_empty() || spent.cost > 0.0).collect())
}

/// `turn`, whose requests are known but not what they cost, with the cost of each model's as the
/// session's count of that model (`counted`) tells: the share of it that the turn's tokens are, each
/// kind weighed as Anthropic prices them beside each other (the same for every model of theirs).
fn priced(turn: Vec<Spent>, counted: &[Spent]) -> Vec<Spent> {
    let weight = |usage: &Usage| {
        let fresh = usage.input_tokens.saturating_sub(usage.cached_tokens).saturating_sub(usage.cache_write_tokens);
        fresh as f64
            + 0.1 * usage.cached_tokens as f64
            + 1.25 * usage.cache_write_tokens as f64
            + 5.0 * usage.output_tokens as f64
    };
    let price = |spent: Spent| {
        let all = counted.iter().find(|all| all.model == spent.model).filter(|all| !all.usage.is_empty());
        let cost = all.map_or(0.0, |all| all.cost * (weight(&spent.usage) / weight(&all.usage)).min(1.0));
        Spent { cost, ..spent }
    };
    turn.into_iter().map(price).collect()
}

/// The calls that started a subagent in `session`, by Claude Code's id of the subagent, which their results
/// name (`agentId: a3ae4e85ac00daf69 (…)`), at their end where the subagent's own answer stands before it.
fn subagents_of(session: &Session) -> HashMap<String, String> {
    fn read(blocks: &[Block], calls: &mut HashMap<String, String>) {
        for block in blocks {
            let Block::Tool(call) = block else { continue };
            if matches!(call.name.as_str(), "Agent" | "Task")
                && let Some((_, rest)) = call.output.as_deref().and_then(|output| output.rsplit_once("agentId: "))
            {
                let end = rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '-').unwrap_or(rest.len());
                if end > 0 {
                    calls.entry(rest[..end].to_owned()).or_insert_with(|| call.id.clone());
                }
            }
            read(&call.sub, calls);
        }
    }
    let mut calls = HashMap::new();
    for entry in &session.entries {
        if let Entry::Reply(reply) = entry {
            read(&reply.blocks, &mut calls);
        }
    }
    calls
}

/// Turns the binary's events into the app's, keeping what a turn needs
/// remembered between them.
#[derive(Debug, Default)]
struct Mapper {
    /// Whether a reply is being written.
    replying: bool,
    /// Whether text or thinking streamed since the last complete message,
    /// which then repeats it and must not be shown twice.
    streamed: bool,
    /// Whether the turn has shown anything at all.
    shown: bool,
    /// The model of the latest message.
    model: String,
    /// The latest message's prompt size: how full the context is.
    context: sdk::Usage,
    /// What the turn's own requests before the latest wrote, in tokens: the binary counts at a turn's
    /// end what all of them wrote, and the context holds the latest one's alone.
    earlier: u64,
    /// The model's own last words in the turn, whole: the turn's end says them again, and a turn
    /// that ends by saying only them has not failed, whatever the binary marks it as.
    answer: String,
    /// The requests the stream last told of, one for the agent and one for each subagent: the one
    /// each is answering, or answered last.
    requests: Vec<Request>,
    /// What the requests before those used since the last turn ended, by model.
    answered: Vec<Spent>,
    /// What the app was last told the turn used so far ([`AgentEvent::Spending`]).
    spending: Spending,
    /// The session's cost so far, as the binary last reported it.
    total: f64,
    /// What the binary had counted for the session by model when it last said, or when the session
    /// was last saved; `None` while that is not known (a session taken up that was saved without it).
    metered: Option<Vec<Spent>>,
    /// The subagents (by the call that started each) whose words streamed
    /// since their last complete message, which then repeats them.
    sub_streamed: HashSet<String>,
    /// The calls that started a subagent. Claude Code reports a command
    /// or a monitor sent to the background as a task too, and those are
    /// no subagents: only these calls are told how their task is doing.
    agents: HashSet<String>,
    /// The follow-ups sent and not taken in yet, by the id they were sent
    /// under; shared with [`ClaudeAgent::follow_up`].
    follow_ups: Arc<Mutex<HashMap<String, Handed>>>,
    /// "Thinking…" is the status, until the reasoning or an answer arrives:
    /// summarised reasoning comes whole, once it is done.
    thinking: bool,
    /// What each task (a subagent, a command sent to the background) was
    /// started for, by the call that started it.
    tasks: HashMap<String, String>,
    /// How long the account's prompt cache keeps what a request used, in
    /// seconds, as a reply that wrote to it last said; 0 until one did.
    cache_kept: u64,
    /// The tasks a subagent started, by their call: Claude Code tells that
    /// subagent when one ends, not the session, so the conversation does not.
    owned: HashSet<String>,
    /// The model and effort the process answers with; shared with
    /// [`ClaudeAgent`], whose model a fallback replaces.
    tuned: Arc<Mutex<(String, String)>>,
    /// What MCP servers asked, by request id; shared with [`ClaudeAgent::decide`].
    elicitations: Arc<Mutex<HashMap<String, Option<Form>>>>,
    /// Claude Code's id of each task, by its call; shared with [`ClaudeAgent::stop_task`].
    task_ids: Arc<Mutex<HashMap<String, String>>>,
    /// The call that started each task, by Claude Code's id of it. A subagent taken up again (a message
    /// to it) keeps its id, and its news may then name another call or none: it is still the first call's.
    calls: HashMap<String, String>,
    /// The calls a later run of a task was named under, each with the call that first started the task:
    /// what that run says and does goes inside the first.
    aliases: HashMap<String, String>,
    /// The subagents at work by their own news, by call, oldest first: what is said of them until Claude
    /// Code lists what runs in the background (binaries before that list never do).
    started: Vec<String>,
    /// What Claude Code last listed as running in the background, once it has: the level that says which
    /// subagents are at work, which a missed end cannot leave standing.
    level: Option<Vec<sdk::BackgroundTask>>,
    /// The commands and monitors the app was told run in the background, by call.
    commands: HashSet<String>,
    /// The subagents the app was last told are at work.
    said: Option<Vec<String>>,
}

impl Mapper {
    /// What the turn that is ending used, by model, what the binary counts for the session by now
    /// (`models`), and what the turn cost. The binary counts the session, not the turn: the turn's is
    /// what was added since the count before it, the requests of its subagents and the binary's own
    /// among them. Where that count is not known, or the binary says none, the turn's `own` requests
    /// are all that is known of it, at `cost`, what the running total grew by.
    ///
    /// A binary that takes a conversation up again goes on from the count it last kept, which is not
    /// always the last it said: one that was ended kept an older one. Its count is then lower than the
    /// one before it, or grew by less than the turn's messages say. Neither is what the turn used (the
    /// whole of a lower count is the session's, all over again): what its messages counted is.
    fn spent(&mut self, models: &[sdk::ModelUsage], own: sdk::Usage, cost: f64) -> (Vec<Spent>, Vec<Spent>, f64) {
        let counted: Vec<Spent> = models.iter().map(counted).collect();
        let before = self.metered.as_ref().filter(|_| !counted.is_empty());
        let prompt = |turn: &[Spent]| turn.iter().map(|spent| spent.usage.input_tokens).sum::<u64>();
        let (turn, cost) = if let Some(before) = before {
            let seen = &self.spending.turn;
            let turn = since(before, &counted)
                .filter(|turn| prompt(turn) >= prompt(seen))
                .unwrap_or_else(|| priced(seen.clone(), &counted));
            let summed: f64 = turn.iter().map(|spent| spent.cost).sum();
            (turn, if summed > 0.0 { summed } else { cost })
        } else {
            let usage = tokens(own);
            let turn =
                if usage.is_empty() { Vec::new() } else { vec![Spent { model: self.model.clone(), usage, cost }] };
            (turn, cost)
        };
        if !counted.is_empty() {
            self.metered = Some(counted.clone());
        }
        (turn, counted, cost)
    }

    /// Counts what a message says it used, and tells the app what the turn used so far when that
    /// changed. The binary counts a turn only when it ends, and a turn can take an hour: until then
    /// its requests are counted here as their messages come, each once (a message says its counts at
    /// its start, again with every piece of it, and at its end, which names no message: it is the
    /// one `by` was writing). Requests the binary makes without a message here (a summary, a
    /// classifier) are not among them: the turn's end counts those too.
    fn meter(&mut self, by: Option<&str>, id: Option<&str>, model: &str, usage: sdk::Usage, out: &mut Vec<AgentEvent>) {
        let at = self.requests.iter().position(|request| request.by.as_deref() == by);
        let at = match (at, id) {
            // More of the message it is writing.
            (Some(at), id) if id.is_none_or(|id| id == self.requests[at].id) => {
                let request = &mut self.requests[at];
                request.usage = most(request.usage, usage);
                if request.model.is_empty() {
                    model.clone_into(&mut request.model);
                }
                at
            }
            // The next one: what the one before it used stands.
            (Some(at), Some(id)) => {
                let before = &self.requests[at];
                count(&mut self.answered, &before.model, tokens(before.usage));
                if by.is_none() {
                    self.earlier = self.earlier.saturating_add(before.usage.output_tokens);
                }
                self.requests[at] =
                    Request { by: by.map(str::to_owned), id: id.to_owned(), model: model.to_owned(), usage };
                at
            }
            (None, Some(id)) => {
                self.requests.push(Request {
                    by: by.map(str::to_owned),
                    id: id.to_owned(),
                    model: model.to_owned(),
                    usage,
                });
                self.requests.len() - 1
            }
            // The end of a message whose start was not seen: nothing says which model wrote it.
            _ => return,
        };
        if by.is_none() && !self.requests[at].id.is_empty() {
            self.context = self.requests[at].usage;
        }
        if !self.replying {
            return;
        }
        let mut turn = self.answered.clone();
        for request in &self.requests {
            count(&mut turn, &request.model, tokens(request.usage));
        }
        turn.sort_by(|a, b| a.model.cmp(&b.model));
        let spending = Spending { context: tokens(self.context), turn };
        if spending != self.spending && !spending.turn.is_empty() {
            self.spending = spending.clone();
            out.push(AgentEvent::Spending { context: spending.context, turn: spending.turn });
        }
    }

    /// Forgets what the turn's messages counted: the turn ended, and said what it used itself.
    fn metered(&mut self) {
        self.requests.clear();
        self.answered.clear();
        self.spending = Spending::default();
        self.earlier = 0;
    }

    /// What the turn's latest request used, which is how full the context is: its prompt as its
    /// messages said it, and what it wrote. The binary counts at a turn's end what all the turn's
    /// own requests wrote together (`wrote`): the latest one's is that less the ones before it, which
    /// is right also where its own last count never came, and never less than its messages said. A
    /// turn of hundreds of requests wrote far more than its context holds.
    fn latest(&self, wrote: u64) -> Usage {
        let last = wrote.saturating_sub(self.earlier).max(self.context.output_tokens);
        Usage { output_tokens: last, ..tokens(self.context) }
    }

    /// Remembers the call `id` if it starts a subagent.
    fn note_agent(&mut self, id: &str, name: &str) {
        if matches!(name, "Agent" | "Task") {
            self.agents.insert(id.to_owned());
        }
    }

    /// The subagents at work outside a turn's wait, by the call that started each, oldest first: those
    /// Claude Code lists as running in the background once it has listed them, else those whose news
    /// said they started and not yet that they ended.
    fn working(&self) -> Vec<String> {
        let Some(level) = &self.level else { return self.started.clone() };
        let mut working: Vec<String> = Vec::new();
        for task in level.iter().filter(|task| !task.ambient && is_subagent(&task.task_type)) {
            // One whose start was not told yet joins with its news, which says the call.
            if let Some(call) = self.calls.get(&task.task_id)
                && !working.contains(call)
            {
                working.push(call.clone());
            }
        }
        working
    }

    /// Tells the app which subagents are at work, when that changed (or `always`).
    fn tell_working(&mut self, always: bool, out: &mut Vec<AgentEvent>) {
        let working = self.working();
        if always || self.said.as_ref() != Some(&working) {
            self.said = Some(working.clone());
            out.push(AgentEvent::Subagents(working));
        }
    }

    /// Claude Code listed what runs in the background now. A command that left the list ended, whether
    /// or not its own news said so (a stop may say nothing else).
    fn background_level(&mut self, tasks: Vec<sdk::BackgroundTask>, out: &mut Vec<AgentEvent>) {
        if let Some(before) = &self.level {
            let gone: Vec<String> = before
                .iter()
                .filter(|was| !tasks.iter().any(|task| task.task_id == was.task_id))
                .filter_map(|was| self.calls.get(&was.task_id))
                .filter(|call| self.commands.contains(*call))
                .cloned()
                .collect();
            for call in gone {
                self.commands.remove(&call);
                self.tasks.remove(&call);
                self.owned.remove(&call);
                if let Ok(mut ids) = self.task_ids.lock() {
                    ids.remove(&call);
                }
                out.push(AgentEvent::Background { id: call, what: String::new(), ended: true });
            }
        }
        self.level = Some(tasks);
        self.tell_working(false, out);
    }

    /// The call a message of a subagent says it belongs to, as the app knows that subagent: a later run
    /// of it, named under another call, is still the first call's.
    fn unalias(&self, event: &mut sdk::Event) {
        let (sdk::Event::TextDelta { parent_tool_use_id: parent, .. }
        | sdk::Event::ThinkingDelta { parent_tool_use_id: parent, .. }
        | sdk::Event::MessageStart { parent_tool_use_id: parent, .. }
        | sdk::Event::MessageDelta { parent_tool_use_id: parent, .. }
        | sdk::Event::ThinkingStarted { parent_tool_use_id: parent }
        | sdk::Event::Assistant { parent_tool_use_id: parent, .. }
        | sdk::Event::User { parent_tool_use_id: parent, .. }) = event
        else {
            return;
        };
        if let Some(first) = parent.as_deref().and_then(|parent| self.aliases.get(parent)) {
            *parent = Some(first.clone());
        }
    }

    fn map(&mut self, mut event: sdk::Event) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        if !self.aliases.is_empty() {
            self.unalias(&mut event);
        }
        // What the model writes ends its "Thinking…".
        if self.thinking
            && matches!(
                &event,
                sdk::Event::TextDelta { parent_tool_use_id: None, .. }
                    | sdk::Event::ThinkingDelta { parent_tool_use_id: None, .. }
                    | sdk::Event::Assistant { parent_tool_use_id: None, .. }
                    | sdk::Event::Result(_)
            )
        {
            self.thinking = false;
            out.push(AgentEvent::Status(String::new()));
        }
        match event {
            sdk::Event::Init(init) => {
                let failed = init.plugin_errors();
                out.push(AgentEvent::Remote(init.session_id));
                out.extend(failed.into_iter().map(|(plugin, why)| AgentEvent::Warning(plugin_failed(&plugin, &why))));
                // Said at each turn's start: the app knows from it that this process says which subagents work.
                self.tell_working(true, &mut out);
            }
            // Claude Code says it runs a turn, at its very start, its own turns included.
            sdk::Event::SessionState(state) if state == "running" => out.push(AgentEvent::Working),
            // The model starts answering: the earliest sign of a turn, and the only one of a turn Claude Code
            // starts by itself (when a task sent to the background ends) until it writes something.
            sdk::Event::MessageStart { id, model, usage, parent_tool_use_id } => {
                if parent_tool_use_id.is_none() {
                    self.begin(&mut out);
                }
                self.meter(parent_tool_use_id.as_deref(), Some(&id), &model, usage, &mut out);
                if parent_tool_use_id.is_none() && !model.is_empty() {
                    self.model = model;
                }
            }
            sdk::Event::MessageDelta { usage, parent_tool_use_id } => {
                self.meter(parent_tool_use_id.as_deref(), None, "", usage, &mut out);
            }
            // Summarised reasoning arrives whole once it is done: until then, say it is under way.
            sdk::Event::ThinkingStarted { parent_tool_use_id: None } => {
                self.begin(&mut out);
                self.thinking = true;
                out.push(AgentEvent::Status("Thinking…".to_owned()));
            }
            sdk::Event::TextDelta { text, parent_tool_use_id: None } => {
                self.begin(&mut out);
                self.streamed = true;
                out.push(AgentEvent::Text(text));
            }
            sdk::Event::ThinkingDelta { text, parent_tool_use_id: None } if !text.is_empty() => {
                self.begin(&mut out);
                self.streamed = true;
                out.push(AgentEvent::Thinking(text));
            }
            sdk::Event::Assistant { id, uuid, blocks, model, parent_tool_use_id: None, usage, error } => {
                self.begin(&mut out);
                // What the model says last is what the turn's end says again. Claude Code's own line
                // on a request that failed stands in a message too, and is not the model's.
                let last = blocks.iter().rev().find_map(|block| match block {
                    sdk::Block::Text(text) => Some(text),
                    _ => None,
                });
                if error.is_none()
                    && model != SYNTHETIC
                    && let Some(text) = last
                {
                    text.clone_into(&mut self.answer);
                }
                self.context = usage;
                self.meter(None, Some(&id), &model, usage, &mut out);
                self.model = model;
                if usage.cache_ttl > 0 {
                    self.cache_kept = usage.cache_ttl;
                }
                // A request that read or wrote the cache keeps the conversation there that much longer.
                let cached = usage.cache_read_input_tokens.saturating_add(usage.cache_creation_input_tokens) > 0;
                if cached && self.cache_kept > 0 {
                    out.push(AgentEvent::Cached(crate::session::unix_now() + self.cache_kept));
                }
                for block in blocks {
                    match block {
                        sdk::Block::Text(text) if !self.streamed => out.push(AgentEvent::Text(text)),
                        sdk::Block::Thinking(text) if !self.streamed && !text.is_empty() => {
                            out.push(AgentEvent::Thinking(text));
                        }
                        sdk::Block::ToolUse { id, name, input } => {
                            self.note_agent(&id, &name);
                            let call = ToolUse { id, name, input: input.to_string(), ..ToolUse::default() };
                            out.push(AgentEvent::ToolCall(call));
                        }
                        _ => {}
                    }
                }
                self.streamed = false;
                // Where the conversation stands in Claude Code's own record of it: a fork is cut there.
                if !uuid.is_empty() {
                    out.push(AgentEvent::Mark(uuid));
                }
                // Claude Code's own message on a refused request: "You've hit your limit · resets 7pm".
                match error {
                    Some(error) if error == "rate_limit" => out.push(AgentEvent::LimitReached),
                    Some(error) => out.push(AgentEvent::Status(error)),
                    None => {}
                }
            }
            // What a subagent says and does goes inside the tool call that started it.
            sdk::Event::TextDelta { text, parent_tool_use_id: Some(parent) } if !text.is_empty() => {
                self.sub_streamed.insert(parent.clone());
                out.push(AgentEvent::Sub { parent, event: Box::new(AgentEvent::Text(text)) });
            }
            sdk::Event::ThinkingDelta { text, parent_tool_use_id: Some(parent) } if !text.is_empty() => {
                self.sub_streamed.insert(parent.clone());
                out.push(AgentEvent::Sub { parent, event: Box::new(AgentEvent::Thinking(text)) });
            }
            sdk::Event::Assistant { id, blocks, model, usage, parent_tool_use_id: Some(parent), .. } => {
                self.meter(Some(&parent), Some(&id), &model, usage, &mut out);
                let streamed = self.sub_streamed.remove(&parent);
                for block in blocks {
                    let event = match block {
                        sdk::Block::Text(_) | sdk::Block::Thinking(_) if streamed => continue,
                        sdk::Block::Text(text) if !text.trim().is_empty() => AgentEvent::Text(text),
                        sdk::Block::Thinking(text) if !text.trim().is_empty() => AgentEvent::Thinking(text),
                        sdk::Block::ToolUse { id, name, input } => {
                            self.note_agent(&id, &name);
                            AgentEvent::ToolCall(ToolUse { id, name, input: input.to_string(), ..ToolUse::default() })
                        }
                        _ => continue,
                    };
                    out.push(AgentEvent::Sub { parent: parent.clone(), event: Box::new(event) });
                }
            }
            sdk::Event::BackgroundTasks(tasks) => self.background_level(tasks, &mut out),
            sdk::Event::Task(mut task) if !task.tool_use_id.is_empty() || self.calls.contains_key(&task.task_id) => {
                // A task is the call that first started it: a later run may name another call, or none.
                match self.calls.get(&task.task_id) {
                    Some(first) if *first != task.tool_use_id => {
                        if !task.tool_use_id.is_empty() {
                            self.aliases.insert(task.tool_use_id.clone(), first.clone());
                        }
                        task.tool_use_id.clone_from(first);
                    }
                    Some(_) => {}
                    None if task.task_id.is_empty() => {}
                    None => {
                        self.calls.insert(task.task_id.clone(), task.tool_use_id.clone());
                    }
                }
                // A command's description may be the whole script it runs.
                task.description = headline(&task.description);
                let at_work = matches!(task.state, sdk::TaskState::Started | sdk::TaskState::Running);
                if let Ok(mut ids) = self.task_ids.lock() {
                    if at_work {
                        if !task.task_id.is_empty() {
                            ids.insert(task.tool_use_id.clone(), task.task_id.clone());
                        }
                    } else {
                        ids.remove(&task.tool_use_id);
                    }
                }
                // A task of a subagent's kind is one, whatever its call is named.
                if is_subagent(&task.task_type) {
                    self.agents.insert(task.tool_use_id.clone());
                }
                if task.state == sdk::TaskState::Started && !task.description.is_empty() {
                    self.tasks.insert(task.tool_use_id.clone(), task.description.clone());
                }
                if task.owned_by_subagent {
                    self.owned.insert(task.tool_use_id.clone());
                }
                let owned =
                    if at_work { self.owned.contains(&task.tool_use_id) } else { self.owned.remove(&task.tool_use_id) };
                if let Some(note) = self.woken_by(&task).filter(|_| !owned) {
                    out.push(AgentEvent::Note(note));
                }
                if self.agents.contains(&task.tool_use_id) {
                    let call = task.tool_use_id.clone();
                    out.push(AgentEvent::Activity { text: activity(&task), id: task.tool_use_id });
                    if !at_work {
                        self.started.retain(|started| *started != call);
                    } else if !self.started.contains(&call) {
                        self.started.push(call);
                    }
                    // Its start may be what names the call of a subagent Claude Code listed already.
                    self.tell_working(false, &mut out);
                } else if task.state != sdk::TaskState::Running {
                    // A command or a monitor: the app lists it while it runs.
                    let ended = task.state != sdk::TaskState::Started;
                    if ended {
                        self.commands.remove(&task.tool_use_id);
                    } else {
                        self.commands.insert(task.tool_use_id.clone());
                    }
                    let what = if ended { String::new() } else { task.description };
                    out.push(AgentEvent::Background { id: task.tool_use_id, what, ended });
                }
            }
            sdk::Event::ContextUsage(usage) => out.push(AgentEvent::Context(context_of(usage))),
            sdk::Event::RateLimit(limit) => {
                let window = |w: sdk::RateWindow| LimitWindow {
                    name: w.name,
                    used: w.utilization,
                    resets: w.resets_at,
                    label: String::new(),
                };
                let mut windows: Vec<LimitWindow> = limit.windows.into_iter().map(window).collect();
                // Refused: the window that decided is full until it starts over, whatever else was said of it
                // (Claude Code names the window and when it lifts, and not always how full it is).
                if limit.status == "rejected" && !limit.kind.is_empty() {
                    let full = LimitWindow {
                        name: limit.kind.clone(),
                        used: 1.0,
                        resets: limit.resets_at,
                        label: String::new(),
                    };
                    match windows.iter_mut().find(|window| window.name == limit.kind) {
                        Some(window) => {
                            window.used = 1.0;
                            if window.resets == 0 {
                                window.resets = limit.resets_at;
                            }
                        }
                        None => windows.push(full),
                    }
                }
                let kind = if limit.status == "rejected" { limit.kind } else { String::new() };
                out.push(AgentEvent::Limits(Limits {
                    at: crate::session::unix_now(),
                    status: limit.status,
                    resets: limit.resets_at,
                    kind,
                    windows,
                }));
            }
            sdk::Event::Status(status) => {
                let busy = status.as_deref() == Some("compacting");
                out.push(AgentEvent::Status(
                    if busy { "Summarising the conversation to make room…" } else { "" }.to_owned(),
                ));
            }
            sdk::Event::Compacted { pre_tokens, post_tokens } => {
                let sizes = if post_tokens > 0 {
                    format!(" · {} → {} tokens", compact(pre_tokens), compact(post_tokens))
                } else {
                    String::new()
                };
                out.push(AgentEvent::Compacted);
                out.push(AgentEvent::Note(format!("Earlier messages were summarised to make room{sizes}")));
            }
            // A follow-up the turn takes in now: the model reads it after the tool results before it.
            sdk::Event::User { replay: true, uuid, parent_tool_use_id: None, .. } => {
                let taken = self.follow_ups.lock().ok().and_then(|mut waiting| waiting.remove(&uuid));
                let taken = taken.map(|handed| handed.message);
                // Claude Code says itself that it came while the agent worked. Its answer is a
                // reply after it, or (when the turn it was sent in had ended) a turn of its own.
                if let Some(message) = taken {
                    out.push(message.taken());
                }
            }
            // Tool results carry ids of their own, a subagent's too.
            sdk::Event::User { blocks, .. } => {
                for block in blocks {
                    if let sdk::Block::ToolResult { tool_use_id, content, is_error } = block {
                        out.push(AgentEvent::ToolResult { id: tool_use_id, output: content, is_error });
                    }
                }
            }
            sdk::Event::Permission(request) => {
                let reason = request.decision_reason.or(request.description).or(request.title).unwrap_or_default();
                // "Always" saves the rules Claude Code suggests: without one it would only allow this once.
                let always = !request.suggestions.is_empty();
                out.push(AgentEvent::Permission(Ask {
                    id: request.request_id,
                    // A question is known by the tool's own name, whatever it is shown as.
                    tool: if request.tool_name == "AskUserQuestion" {
                        request.tool_name
                    } else {
                        request.display_name.unwrap_or(request.tool_name)
                    },
                    summary: tools::summary(&request.input),
                    input: request.input.to_string(),
                    reason,
                    call: request.tool_use_id.unwrap_or_default(),
                    always,
                    ..Ask::default()
                }));
            }
            sdk::Event::HostCall(call) => {
                let (id, name, input) = (call.request_id, call.tool, call.input.to_string());
                out.push(AgentEvent::Host { id, name, input });
            }
            sdk::Event::PermissionCancelled { request_id } => {
                if let Ok(mut asked) = self.elicitations.lock() {
                    asked.remove(&request_id);
                }
                out.push(AgentEvent::PermissionGone(request_id));
            }
            sdk::Event::Elicitation(asked) => out.push(AgentEvent::Permission(self.elicited(asked))),
            sdk::Event::PermissionDenied { tool_use_id, .. } if !tool_use_id.is_empty() => {
                out.push(AgentEvent::Denied(tool_use_id));
            }
            sdk::Event::RefusalFallback { original_model, fallback_model, whole_session } => {
                let (declined, answered) = (model_name(&original_model), model_name(&fallback_model));
                out.push(AgentEvent::Note(if whole_session {
                    format!("{declined} declined this request, so {answered} answered it and goes on with the session")
                } else {
                    format!("{declined} declined a subagent's request, so {answered} answered it")
                }));
                if whole_session && !fallback_model.is_empty() {
                    // The process answers with it now: no change to make when the session's model says so too.
                    if let Ok(mut tuned) = self.tuned.lock() {
                        tuned.0.clone_from(&fallback_model);
                    }
                    out.push(AgentEvent::Model(fallback_model));
                }
            }
            sdk::Event::Refused { model } => {
                out.push(AgentEvent::Note(format!("{} declined this request", model_name(&model))));
            }
            // The process's own list: the commands and skills of the session's folder are in it.
            sdk::Event::Ready(info) => {
                out.push(AgentEvent::Commands(commands(&info.commands)));
                // And the account's models as Claude Code lists them now, which is not always as it did
                // when the app last asked.
                if !info.models.is_empty() {
                    out.push(AgentEvent::Offer { models: info.models, version: info.version });
                }
            }
            sdk::Event::Commands(listed) => out.push(AgentEvent::Commands(commands(&listed))),
            sdk::Event::WritesLost { error_code, transcript } => {
                let why = match error_code.as_str() {
                    "ENOSPC" => "the disk is full".to_owned(),
                    "EDQUOT" => "the disk quota is used up".to_owned(),
                    other => format!("error {other}"),
                };
                out.push(AgentEvent::Warning(if transcript {
                    format!("Claude Code could not save all of this conversation ({why}): resuming it later may miss part of it.")
                } else {
                    format!("Claude Code could not save its settings ({why}).")
                }));
            }
            sdk::Event::PromptSuggestion(text) => out.push(AgentEvent::Suggestion(text)),
            sdk::Event::Result(result) => {
                self.begin(&mut out);
                let said = result.result.filter(|text| !text.trim().is_empty());
                // A turn that showed nothing (a command's output, an error) still says something.
                if !self.shown
                    && let Some(text) = &said
                {
                    out.push(AgentEvent::Text(text.clone()));
                }
                // Claude Code marks a turn for two things with words in it: a request that failed, whose
                // line the turn's end repeats, and a turn that finished while auto mode left calls of it
                // unchecked, which ends with the model's own last words. Those are in the reply, and
                // each call that did not run says so itself (`AgentEvent::Denied`): nothing failed.
                let repeats = |text: &str| !self.answer.is_empty() && text.trim() == self.answer.trim();
                let problem = match (result.is_error, said) {
                    (false, _) => None,
                    (true, Some(text)) if self.shown && !repeats(&text) => Some(text),
                    (true, Some(_)) if self.shown && result.subtype == "success" => None,
                    (true, _) => Some(format!("The turn ended with an error ({}).", result.subtype)),
                };
                // The binary reports the session's running total.
                let total = result.total_cost_usd.unwrap_or(self.total);
                let cost = (total - self.total).max(0.0);
                self.total = total.max(self.total);
                let (turn, counted, cost) = self.spent(&result.model_usage, result.usage, cost);
                let usage = self.latest(result.usage.output_tokens);
                self.metered();
                if !turn.is_empty() || !counted.is_empty() {
                    out.push(AgentEvent::Spent { turn, total: counted });
                }
                out.push(AgentEvent::ReplyEnded {
                    wire: crate::Wire::Messages,
                    raw: Vec::new(),
                    model: std::mem::take(&mut self.model),
                    usage,
                    cost,
                    problem: problem.clone().unwrap_or_default(),
                });
                if result.context_window > 0 {
                    out.push(AgentEvent::Window(result.context_window));
                }
                out.push(AgentEvent::Status(String::new()));
                // Claude Code counts what a person typed; what else waits is known here.
                let others = |waiting: &HashMap<String, Handed>| {
                    waiting.values().filter(|handed| !handed.dropped && !handed.message.by.is_user()).count() as u64
                };
                let others = self.follow_ups.lock().map_or(0, |waiting| others(&waiting));
                let queued = result.queued_turn_count.saturating_add(others);
                if queued > 0 {
                    out.push(AgentEvent::Queued(queued));
                }
                out.push(AgentEvent::TurnEnded { problem });
                (self.replying, self.shown, self.streamed) = (false, false, false);
                self.answer.clear();
                // Not past the end: what this turn showed is not the next one's.
                return out;
            }
            sdk::Event::Retry { attempt, max_retries, delay_ms, error } => {
                let wait = (delay_ms / 1000).max(1);
                out.push(AgentEvent::Status(format!("{error}. Trying again in {wait}s ({attempt}/{max_retries})…")));
            }
            sdk::Event::Closed { exit_code, error } => {
                let why = error.or_else(|| exit_code.filter(|code| *code != 0).map(|code| format!("exit code {code}")));
                if self.replying {
                    let problem = format!(
                        "The Claude Agent stopped unexpectedly{}.",
                        why.as_ref().map_or_else(String::new, |why| format!(": {why}"))
                    );
                    // No end says what the turn used: what its messages counted is all that is known.
                    let turn = std::mem::take(&mut self.spending.turn);
                    let usage = if turn.is_empty() { Usage::default() } else { tokens(self.context) };
                    if !turn.is_empty() {
                        out.push(AgentEvent::Spent { turn, total: Vec::new() });
                    }
                    out.push(AgentEvent::ReplyEnded {
                        wire: crate::Wire::Messages,
                        raw: Vec::new(),
                        model: std::mem::take(&mut self.model),
                        usage,
                        cost: 0.0,
                        problem: problem.clone(),
                    });
                    out.push(AgentEvent::TurnEnded { problem: Some(problem) });
                    self.replying = false;
                }
                self.metered();
                self.answer.clear();
                out.push(AgentEvent::Disconnected(why));
            }
            // Subagent chatter, hook and status frames.
            _ => {}
        }
        self.shown |= out
            .iter()
            .any(|event| matches!(event, AgentEvent::Text(_) | AgentEvent::Thinking(_) | AgentEvent::ToolCall(_)));
        out
    }

    /// The line that says why the agent goes on by itself: a task sent to
    /// the background ended while no turn ran, and Claude Code answers it in
    /// a turn of its own. `None` for anything else.
    fn woken_by(&mut self, task: &sdk::Task) -> Option<String> {
        let how = match task.state {
            sdk::TaskState::Completed => "finished",
            sdk::TaskState::Failed => "failed",
            sdk::TaskState::Stopped => "was stopped",
            sdk::TaskState::Started | sdk::TaskState::Running => return None,
        };
        let what = self.tasks.remove(&task.tool_use_id);
        if self.replying {
            return None;
        }
        let kind = if self.agents.contains(&task.tool_use_id) { "A subagent" } else { "A background task" };
        Some(match what {
            Some(what) => format!("{kind} {how}: {what}"),
            None => format!("{kind} {how}"),
        })
    }

    /// The card an MCP server's question rides on: a form is asked as
    /// questions, a page to open and a bare go-ahead as an approval. What
    /// the answer fills in is kept until it is given.
    fn elicited(&self, asked: sdk::Elicitation) -> Ask {
        let message: String = asked.message.trim().chars().take(600).collect();
        let form = asked.url.is_none().then(|| Form::new(&message, &asked.schema, &asked.order)).flatten();
        let ask = match (&asked.url, &form) {
            (_, Some(form)) => Ask { tool: QUESTION_TOOL.to_owned(), input: form.questions(), ..Ask::default() },
            (Some(url), None) => {
                Ask { tool: "a page".to_owned(), summary: url.clone(), link: url.clone(), ..Ask::default() }
            }
            (None, None) => Ask { tool: "your go-ahead".to_owned(), summary: message.clone(), ..Ask::default() },
        };
        if let Ok(mut waiting) = self.elicitations.lock() {
            waiting.insert(asked.request_id.clone(), form);
        }
        Ask { id: asked.request_id, from: asked.server, reason: message, ..ask }
    }

    /// Starts the turn's reply if nothing did yet. The whole turn is one
    /// reply: the binary keeps the context, so nothing is replayed from it.
    fn begin(&mut self, out: &mut Vec<AgentEvent>) {
        if !self.replying {
            self.replying = true;
            out.push(AgentEvent::ReplyStarted);
        }
    }
}

/// A model as the conversation names it: `claude-opus-4-8` is `Opus 4.8`,
/// and a name it does not know is left as it is.
fn model_name(id: &str) -> String {
    let Some(rest) = id.trim().strip_prefix("claude-") else { return id.trim().to_owned() };
    let mut words: Vec<String> = Vec::new();
    let mut version: Vec<&str> = Vec::new();
    for part in rest.split('-').filter(|part| !part.is_empty()) {
        if part.bytes().all(|byte| byte.is_ascii_digit()) {
            // A date (`20251001`) says when, not which.
            if part.len() < 8 {
                version.push(part);
            }
            continue;
        }
        if !version.is_empty() {
            words.push(version.join("."));
            version.clear();
        }
        words.push(capitalised(part));
    }
    if !version.is_empty() {
        words.push(version.join("."));
    }
    if words.is_empty() { id.trim().to_owned() } else { words.join(" ") }
}

/// Slash commands as the app lists them: each its name and the first line of what it does.
fn commands(listed: &[sdk::SlashCommand]) -> Vec<(String, String)> {
    listed
        .iter()
        .map(|command| {
            let line = command.description.lines().next().unwrap_or_default();
            (command.name.clone(), line.chars().take(160).collect())
        })
        .collect()
}

/// What to tell the user of a plugin Claude Code could not load.
fn plugin_failed(plugin: &str, why: &str) -> String {
    let why = why.trim().trim_end_matches('.');
    match (plugin.is_empty(), why.is_empty()) {
        (false, false) => format!("Claude Code could not load the plugin {plugin}: {why}."),
        (false, true) => format!("Claude Code could not load the plugin {plugin}."),
        (true, _) => format!("Claude Code could not load a plugin: {why}."),
    }
}

/// What Claude Code says its context holds, as the session keeps it: the kinds that are in it, each
/// with what it is made of where that was said, and the room kept free for summarising. Tools that
/// are loaded only when searched for, and free space, are not in it.
fn context_of(usage: sdk::ContextUsage) -> Vec<ContextPart> {
    let sdk::ContextUsage { categories, details } = usage;
    let made_of = |category: &str| -> Vec<ContextPart> {
        let mut parts: Vec<ContextPart> = Vec::new();
        for detail in details.iter().filter(|detail| detail.category == category) {
            let name = match category {
                "messages" => match detail.name.as_str() {
                    "tool_calls" => "Tool calls",
                    "tool_results" => "Tool results",
                    "attachments" => "Attachments",
                    "assistant" => "Replies",
                    "user" => "Your messages",
                    other => other,
                }
                .to_owned(),
                // A memory file by its name and the folder it is in: enough to tell two apart.
                "memory_files" => {
                    let mut last: Vec<&str> =
                        detail.name.rsplit(['/', '\\']).filter(|part| !part.is_empty()).take(2).collect();
                    last.reverse();
                    last.join("/")
                }
                _ => detail.name.clone(),
            };
            // An MCP server's tools count as one.
            match parts.iter_mut().find(|part| category == "mcp_tools" && part.name == name) {
                Some(part) => part.tokens += detail.tokens,
                None => parts.push(ContextPart::new(name, detail.tokens)),
            }
        }
        parts
    };
    let held = categories.into_iter().filter(|part| part.tokens > 0 && matches!(part.kind.as_str(), "used" | "buffer"));
    held.map(|part| ContextPart {
        parts: made_of(&part.id),
        reserved: part.kind == "buffer",
        ..ContextPart::new(part.name, part.tokens)
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::session::Reply;

    /// A turn's start as Claude Code says it, with `raw` for what is read from the message itself.
    fn init(raw: Value) -> sdk::Event {
        sdk::Event::Init(sdk::Init {
            session_id: "s".into(),
            model: String::new(),
            cwd: String::new(),
            tools: Vec::new(),
            mcp_servers: Vec::new(),
            permission_mode: String::new(),
            raw,
        })
    }

    /// A whole message of the agent's, or of the subagent the call `parent` started.
    fn said(parent: Option<&str>, blocks: Vec<sdk::Block>) -> sdk::Event {
        sdk::Event::Assistant {
            id: String::new(),
            uuid: String::new(),
            blocks,
            model: "m".into(),
            parent_tool_use_id: parent.map(str::to_owned),
            usage: sdk::Usage::default(),
            error: None,
        }
    }

    fn call(id: &str, name: &str) -> sdk::Block {
        sdk::Block::ToolUse { id: id.into(), name: name.into(), input: json!({}) }
    }

    /// What Claude Code puts in the user's place, for the agent or for the subagent of `parent`.
    fn user(parent: Option<&str>, block: sdk::Block) -> sdk::Event {
        sdk::Event::User {
            blocks: vec![block],
            parent_tool_use_id: parent.map(str::to_owned),
            uuid: String::new(),
            replay: false,
        }
    }

    #[test]
    fn the_context_keeps_what_its_kinds_are_made_of() {
        let category = |id: &str, name: &str, tokens: u64, kind: &str| sdk::ContextCategory {
            id: id.into(),
            name: name.into(),
            tokens,
            kind: kind.into(),
        };
        let detail = |category: &str, name: &str, tokens: u64| sdk::ContextDetail {
            category: category.into(),
            name: name.into(),
            tokens,
        };
        let usage = sdk::ContextUsage {
            categories: vec![
                category("system_prompt", "System prompt", 3_000, "used"),
                category("mcp_tools", "MCP tools", 720, "used"),
                category("mcp_tools_deferred", "MCP tools (deferred)", 9_000, "deferred"),
                category("memory_files", "Memory files", 800, "used"),
                category("skills", "Skills", 200, "used"),
                category("messages", "Messages", 50_000, "used"),
                category("agents", "Custom agents", 0, "used"),
                category("autocompact_buffer", "Autocompact buffer", 33_000, "buffer"),
                category("free_space", "Free space", 900_000, "free"),
            ],
            details: vec![
                detail("skills", "pdf", 120),
                detail("skills", "fstack:four-mode", 80),
                detail("memory_files", "/home/u/work/CLAUDE.md", 800),
                detail("mcp_tools", "github", 310),
                detail("mcp_tools", "docs", 120),
                detail("mcp_tools", "github", 290),
                detail("messages", "tool_results", 40_000),
                detail("messages", "assistant", 6_000),
                detail("messages", "user", 4_000),
            ],
        };
        let parts = context_of(usage);
        let names: Vec<_> = parts.iter().map(|part| (part.name.as_str(), part.tokens, part.reserved)).collect();
        let kept = [
            ("System prompt", 3_000, false),
            ("MCP tools", 720, false),
            ("Memory files", 800, false),
            ("Skills", 200, false),
            ("Messages", 50_000, false),
            ("Autocompact buffer", 33_000, true),
        ];
        assert_eq!(names, kept, "what is deferred, empty or free is not in the context");
        let made_of = |at: usize| -> Vec<(&str, u64)> {
            parts[at].parts.iter().map(|part| (part.name.as_str(), part.tokens)).collect()
        };
        assert_eq!(made_of(1), [("github", 600), ("docs", 120)], "a server's tools count as one");
        assert_eq!(made_of(2), [("work/CLAUDE.md", 800)]);
        assert_eq!(made_of(3), [("pdf", 120), ("fstack:four-mode", 80)]);
        assert_eq!(made_of(4), [("Tool results", 40_000), ("Replies", 6_000), ("Your messages", 4_000)]);
        assert_eq!(parts[3].name, ContextPart::SKILLS, "which is how a message that starts a skill is told");
    }

    /// The installers run as their makers publish them, in the system's own shell, with no account's folder.
    #[test]
    fn an_installer_is_its_makers_one_line_command() {
        let claude = claude_install();
        let codex = crate::codex::codex_install();
        assert!(claude.env.is_empty() && codex.env.is_empty(), "installed once for every account");
        if cfg!(windows) {
            assert_eq!(claude.program, PathBuf::from("powershell.exe"));
            assert_eq!(claude.args, ["-NoProfile", "-Command", "irm https://claude.ai/install.ps1 | iex"]);
            assert_eq!(codex.args[2], "irm https://chatgpt.com/codex/install.ps1 | iex");
        } else {
            assert_eq!(claude.program, PathBuf::from("sh"));
            assert_eq!(claude.args, ["-c", "curl -fsSL https://claude.ai/install.sh | bash"]);
            assert_eq!(codex.args[1], "curl -fsSL https://chatgpt.com/codex/install.sh | sh");
        }
    }

    #[test]
    fn plugins_that_did_not_load_are_told() {
        let failed = json!({ "plugin_errors": [
            { "plugin": "lint@team", "type": "hook-load-failed", "message": "hooks.json is not valid JSON." },
            { "plugin": "", "type": "x", "message": "gone" },
        ] });
        let out = Mapper::default().map(init(failed));
        let warned: Vec<&str> = out
            .iter()
            .filter_map(|e| if let AgentEvent::Warning(text) = e { Some(text.as_str()) } else { None })
            .collect();
        assert_eq!(
            warned,
            [
                "Claude Code could not load the plugin lint@team: hooks.json is not valid JSON.",
                "Claude Code could not load a plugin: gone."
            ]
        );
        assert!(matches!(&out[0], AgentEvent::Remote(id) if id == "s"));
    }

    #[test]
    fn always_allow_is_offered_only_with_a_rule_to_save() {
        let asked = |suggestions: Vec<Value>| {
            let request = sdk::PermissionRequest {
                request_id: "r".into(),
                tool_name: "Bash".into(),
                input: json!({ "command": "cargo test" }),
                tool_use_id: Some("toolu_1".into()),
                title: None,
                display_name: None,
                description: None,
                decision_reason: None,
                suggestions,
            };
            let out = Mapper::default().map(sdk::Event::Permission(request));
            match out.as_slice() {
                [AgentEvent::Permission(ask)] if ask.call == "toolu_1" => ask.always,
                other => panic!("one approval, of its call: {other:?}"),
            }
        };
        assert!(asked(vec![json!({ "type": "addRules", "behavior": "allow" })]));
        assert!(!asked(Vec::new()), "nothing to save: a second allow");
    }

    #[test]
    fn only_subagents_hear_of_their_tasks() {
        let mut mapper = Mapper::default();
        let task = |id: &str, kind: &str, state: sdk::TaskState| {
            sdk::Event::Task(sdk::Task {
                tool_use_id: id.into(),
                task_type: kind.into(),
                state,
                ..sdk::Task::default()
            })
        };
        let news = |out: Vec<AgentEvent>| -> Vec<String> {
            out.into_iter()
                .filter_map(|e| if let AgentEvent::Activity { id, .. } = e { Some(id) } else { None })
                .collect()
        };
        mapper.map(said(None, vec![call("b1", "Bash"), call("m1", "Monitor"), call("a1", "Agent")]));
        // A command and a monitor sent to the background are tasks, but no subagents.
        for (id, kind) in [("b1", "local_bash"), ("m1", "monitor_mcp"), ("a1", "local_agent")] {
            let mut said = news(mapper.map(task(id, kind, sdk::TaskState::Started)));
            said.extend(news(mapper.map(task(id, "", sdk::TaskState::Completed))));
            let expected: &[&str] = if id == "a1" { &["a1", "a1"] } else { &[] };
            assert_eq!(said, expected, "{id}");
        }
        // Those are listed as running in the background instead, and only those.
        let listed = |out: Vec<AgentEvent>| out.iter().any(|e| matches!(e, AgentEvent::Background { .. }));
        assert!(listed(mapper.map(task("b2", "local_bash", sdk::TaskState::Started))));
        assert!(!listed(mapper.map(task("b2", "", sdk::TaskState::Running))), "only its start and end");
        assert!(listed(mapper.map(task("b2", "", sdk::TaskState::Failed))));
        assert!(!listed(mapper.map(task("a2", "local_agent", sdk::TaskState::Started))));
        // A call of another name is a subagent when its task says so.
        assert_eq!(news(mapper.map(task("r1", "remote_agent", sdk::TaskState::Started))), ["r1"]);
        assert_eq!(news(mapper.map(task("r1", "", sdk::TaskState::Completed))), ["r1"]);
    }

    #[test]
    fn subagents_at_work_follow_claude_codes_list_across_turns() {
        let mut mapper = Mapper::default();
        let news = |call: &str, task_id: &str, kind: &str, state| {
            sdk::Event::Task(sdk::Task {
                tool_use_id: call.into(),
                task_id: task_id.into(),
                state,
                description: "Billing helper".into(),
                task_type: kind.into(),
                ..sdk::Task::default()
            })
        };
        let level = |ids: &[(&str, &str)]| {
            sdk::Event::BackgroundTasks(
                ids.iter()
                    .map(|(task_id, kind)| sdk::BackgroundTask {
                        task_id: (*task_id).into(),
                        task_type: (*kind).into(),
                        description: String::new(),
                        ambient: false,
                    })
                    .collect(),
            )
        };
        let working = |out: &[AgentEvent]| {
            out.iter().rev().find_map(|event| match event {
                AgentEvent::Subagents(ids) => Some(ids.clone()),
                _ => None,
            })
        };
        // Before Claude Code lists anything, a subagent's own news says it works, and its end that it no longer does.
        let out = mapper.map(news("toolu_a", "a1", "local_agent", sdk::TaskState::Started));
        assert_eq!(working(&out), Some(vec!["toolu_a".to_owned()]));
        assert_eq!(working(&mapper.map(news("toolu_a", "a1", "", sdk::TaskState::Running))), None, "no change");
        // The list is told at each turn's start, so the app knows this process says it.
        assert_eq!(working(&mapper.map(init(Value::Null))), Some(vec!["toolu_a".to_owned()]));
        // Once Claude Code lists what runs in the background, the list decides: a missed end leaves nothing standing.
        assert_eq!(working(&mapper.map(level(&[("a1", "local_agent")]))), None, "the same");
        assert_eq!(working(&mapper.map(level(&[]))), Some(Vec::new()));
        // A subagent listed before its start is told joins with its start, which names its call.
        assert_eq!(working(&mapper.map(level(&[("a2", "local_agent"), ("b1", "local_bash")]))), None);
        let out = mapper.map(news("toolu_b", "a2", "local_agent", sdk::TaskState::Started));
        assert_eq!(working(&out), Some(vec!["toolu_b".to_owned()]));
        // It ends, and a message to it takes it up again: the later run names the message's call, or none,
        // and is still the first call's, whose card it goes into.
        mapper.map(news("toolu_b", "a2", "", sdk::TaskState::Completed));
        assert_eq!(working(&mapper.map(level(&[]))), Some(Vec::new()));
        let resumed = mapper.map(news("toolu_send", "a2", "local_agent", sdk::TaskState::Started));
        assert!(resumed.iter().any(|e| matches!(e, AgentEvent::Activity { id, .. } if id == "toolu_b")), "{resumed:?}");
        assert_eq!(working(&mapper.map(level(&[("a2", "local_agent")]))), Some(vec!["toolu_b".to_owned()]));
        let quiet = mapper.map(news("", "a2", "", sdk::TaskState::Running));
        assert!(quiet.iter().any(|e| matches!(e, AgentEvent::Activity { id, .. } if id == "toolu_b")), "{quiet:?}");
        let said = sdk::Event::TextDelta { text: "on it".into(), parent_tool_use_id: Some("toolu_send".into()) };
        let out = mapper.map(said);
        assert!(
            matches!(&out[..], [AgentEvent::Sub { parent, .. }] if parent == "toolu_b"),
            "what it says goes inside the first call: {out:?}"
        );
        // News of a task no call was ever named for has nowhere to go.
        assert!(mapper.map(news("", "zz", "local_agent", sdk::TaskState::Started)).is_empty());
        // Housekeeping is no work, and a command is listed apart.
        let mut quiet = level(&[("a2", "local_agent"), ("b9", "local_bash")]);
        if let sdk::Event::BackgroundTasks(tasks) = &mut quiet {
            tasks.push(sdk::BackgroundTask {
                task_id: "w".into(),
                task_type: "local_agent".into(),
                ambient: true,
                ..sdk::BackgroundTask::default()
            });
        }
        assert_eq!(working(&mapper.map(quiet)), None);
    }

    #[test]
    fn a_subagent_of_an_earlier_process_is_still_its_first_calls() {
        let agent = |id: &str, output: &str, sub: Vec<Block>| {
            let (id, output) = (id.to_owned(), Some(output.to_owned()));
            Block::Tool(ToolUse { id, name: "Agent".into(), output, sub, ..ToolUse::default() })
        };
        // As Claude Code writes them: one sent to the background, one waited for whose answer names another,
        // and one a subagent started; and what has no id, or is no subagent's.
        let launched = "Async agent launched successfully. (Never quote the agentId below.)\nagentId: a867d95a0fe65abd6 \
            (internal ID - do not mention to user. Use SendMessage with to: 'a867d95a0fe65abd6')";
        let nested = agent("toolu_in", "Found.\nagentId: a3 (use SendMessage)", Vec::new());
        let read = Block::Tool(ToolUse {
            id: "toolu_read".into(),
            name: "Read".into(),
            output: Some("agentId: a4".into()),
            ..ToolUse::default()
        });
        let blocks = vec![
            agent("toolu_first", launched, vec![nested]),
            agent("toolu_waited", "It said agentId: a867 there.\nagentId: a2", Vec::new()),
            agent("toolu_cut", "agentId: ", Vec::new()),
            read,
        ];
        let mut session = Session::new("a");
        session.entries.push(Entry::from(Reply { blocks, ..Reply::default() }));
        let calls = subagents_of(&session);
        let named = |id: &str| calls.get(id).map(String::as_str);
        assert_eq!(calls.len(), 3, "{calls:?}");
        assert_eq!(named("a867d95a0fe65abd6"), Some("toolu_first"));
        assert_eq!((named("a2"), named("a3")), (Some("toolu_waited"), Some("toolu_in")));
        // The app was started again, and a message takes the first up: its news names the message's call.
        let mut mapper = Mapper { agents: calls.values().cloned().collect(), calls, ..Mapper::default() };
        let resumed = mapper.map(sdk::Event::Task(sdk::Task {
            tool_use_id: "toolu_send".into(),
            task_id: "a867d95a0fe65abd6".into(),
            task_type: "local_agent".into(),
            ..sdk::Task::default()
        }));
        assert!(resumed.contains(&AgentEvent::Subagents(vec!["toolu_first".into()])), "{resumed:?}");
        let of = |e: &AgentEvent| matches!(e, AgentEvent::Activity { id, .. } if id == "toolu_first");
        assert!(resumed.iter().any(of), "its card says how it does: {resumed:?}");
        let said = sdk::Event::TextDelta { text: "on it".into(), parent_tool_use_id: Some("toolu_send".into()) };
        assert!(matches!(&mapper.map(said)[..], [AgentEvent::Sub { parent, .. }] if parent == "toolu_first"));
    }

    #[test]
    fn a_command_that_leaves_claude_codes_list_has_ended() {
        let mut mapper = Mapper::default();
        let started = sdk::Event::Task(sdk::Task {
            tool_use_id: "toolu_c".into(),
            task_id: "b1".into(),
            state: sdk::TaskState::Started,
            description: "pnpm test".into(),
            task_type: "local_bash".into(),
            ..sdk::Task::default()
        });
        let listed = |ids: &[&str]| {
            sdk::Event::BackgroundTasks(
                ids.iter()
                    .map(|id| sdk::BackgroundTask {
                        task_id: (*id).into(),
                        task_type: "local_bash".into(),
                        ..sdk::BackgroundTask::default()
                    })
                    .collect(),
            )
        };
        // Not listed yet (the order of the two is not promised): it is not taken for ended.
        assert!(mapper.map(listed(&[])).iter().all(|e| !matches!(e, AgentEvent::Background { .. })));
        let out = mapper.map(started);
        assert_eq!(out, [AgentEvent::Background { id: "toolu_c".into(), what: "pnpm test".into(), ended: false }]);
        mapper.map(listed(&["b1"]));
        // Stopped with nothing but its leaving the list: it ended, once.
        let ended = AgentEvent::Background { id: "toolu_c".into(), what: String::new(), ended: true };
        assert!(mapper.map(listed(&[])).contains(&ended));
        assert!(!mapper.map(listed(&[])).contains(&ended));
        assert!(mapper.task_ids.lock().unwrap().is_empty());
    }

    #[test]
    fn plan_checks() {
        let w = |name: &str, used: f64| sdk::RateWindow {
            name: name.into(),
            utilization: used,
            resets_at: 9,
            ..sdk::RateWindow::default()
        };
        let answer = |windows: Vec<sdk::RateWindow>, models: Option<Vec<sdk::RateWindow>>| sdk::PlanUsage {
            available: true,
            limits: Some(sdk::PlanLimits { windows, models }),
            ..sdk::PlanUsage::default()
        };
        let seen = |check: PlanCheck| match check {
            PlanCheck::Limits { limits, complete } => {
                assert_eq!((limits.at, limits.status.as_str(), limits.resets), (5, "", 0));
                let names = limits.windows.into_iter().map(|w| (w.name, w.used, w.label)).collect::<Vec<_>>();
                (names, complete)
            }
            other => panic!("no limits: {other:?}"),
        };
        let plan = || vec![w("five_hour", 0.05), w("seven_day", 0.11), w("seven_day_oauth_apps", 0.5)];
        // As Claude Code 2.1.322 answers: Fable's week is the one the replies call `seven_day_overage_included`.
        let (names, complete) = seen(plan_check(answer(plan(), Some(vec![w("Fable", 0.22)])), 5).unwrap());
        let fable = ("seven_day_overage_included".to_owned(), 0.22, "Fable".to_owned());
        assert_eq!(
            names,
            [("five_hour".to_owned(), 0.05, String::new()), ("seven_day".to_owned(), 0.11, String::new()), fable],
            "the week of other apps is no limit of Claude Code's turns"
        );
        assert!(complete);
        // From what it kept: nothing of the models' weeks.
        let (names, complete) = seen(plan_check(answer(plan(), None), 5).unwrap());
        assert_eq!((names.len(), complete), (2, false));
        // Several models' weeks are named after them; one the plan has anyway is not shown twice.
        let models = vec![w("Opus", 0.3), w("Fable 2", 0.4)];
        let with_opus = vec![w("five_hour", 0.05), w("seven_day_opus", 0.3)];
        let (names, _) = seen(plan_check(answer(with_opus, Some(models)), 5).unwrap());
        let names: Vec<&str> = names.iter().map(|(name, ..)| name.as_str()).collect();
        assert_eq!(names, ["five_hour", "seven_day_opus", "seven_day_fable_2"]);

        let none = sdk::PlanUsage { available: false, ..sdk::PlanUsage::default() };
        assert_eq!(plan_check(none, 5).unwrap(), PlanCheck::NoPlan);
        let unavailable = sdk::PlanUsage { available: true, ..sdk::PlanUsage::default() };
        assert_eq!(plan_check(unavailable, 5).unwrap(), PlanCheck::Unavailable);
        let nameless = answer(vec![w("seven_day_oauth_apps", 0.5)], Some(Vec::new()));
        assert!(matches!(plan_check(nameless, 5), Err(sdk::Error::Unsupported(_))), "a shape not known here");
    }

    /// Asks the installed Claude Code where its own account's plan limits stand: nothing is used.
    #[test]
    #[ignore = "starts the installed Claude Code"]
    fn checks_an_accounts_plan_limits() {
        let PlanCheck::Limits { limits, complete } = claude_usage(&Connection::claude_agent()).unwrap() else {
            panic!("no plan limits")
        };
        for window in &limits.windows {
            println!("{} {:.0}% {} {}", window.name, window.used * 100.0, window.resets, window.label);
        }
        assert!(complete && limits.windows.iter().any(|window| window.name == "five_hour"));
    }

    /// Asks the installed Claude Code about its own account's MCP servers: it is only started, so nothing is used.
    #[test]
    #[ignore = "starts the installed Claude Code"]
    fn lists_an_accounts_mcp_servers() {
        let servers = claude_connectors(&Connection::claude_agent()).unwrap();
        for server in &servers {
            println!(
                "{} · {} · {} · {} tools {}",
                server.name, server.status, server.source, server.tools, server.error
            );
        }
        assert!(!servers.is_empty() && servers.iter().all(|server| server.status != "pending"));
    }

    #[test]
    fn a_subagents_own_task_ending_between_turns_says_nothing() {
        // Claude Code 2.1.322 reports a subagent's own commands as tasks too, with `owned_by_subagent`; their
        // end goes to the subagent, so no turn of the session follows it.
        let mut mapper = Mapper::default();
        let task = |state: sdk::TaskState, owned_by_subagent: bool| {
            sdk::Event::Task(sdk::Task {
                tool_use_id: "s1".into(),
                task_type: "local_bash".into(),
                state,
                description: if owned_by_subagent { "List the releases".into() } else { String::new() },
                owned_by_subagent,
                ..sdk::Task::default()
            })
        };
        mapper.map(task(sdk::TaskState::Started, true));
        let ended = mapper.map(task(sdk::TaskState::Completed, false));
        assert!(!ended.iter().any(|event| matches!(event, AgentEvent::Note(_))), "{ended:?}");
        assert!(mapper.owned.is_empty());
    }

    #[test]
    fn a_turn_claude_code_starts_by_itself_shows_at_once() {
        // As Claude Code 2.1.322 does it: a command sent to the background ends after the turn did; a new turn
        // starts, the model thinks a while, and its summarised reasoning arrives whole.
        let mut mapper = Mapper::default();
        let task = |state: sdk::TaskState, description: &str| {
            sdk::Event::Task(sdk::Task {
                tool_use_id: "b1".into(),
                task_type: "local_bash".into(),
                state,
                description: description.into(),
                ..sdk::Task::default()
            })
        };
        let started = mapper.map(said(None, vec![call("b1", "Bash")]));
        assert_eq!(started[0], AgentEvent::ReplyStarted);
        // While it runs, the app lists it.
        assert_eq!(
            mapper.map(task(sdk::TaskState::Started, "Wait for the build")),
            [AgentEvent::Background { id: "b1".into(), what: "Wait for the build".into(), ended: false }]
        );
        mapper.map(result(false, None, 0.0));
        // Between turns, its end says why the agent goes on.
        assert_eq!(
            mapper.map(task(sdk::TaskState::Completed, "")),
            [
                AgentEvent::Note("A background task finished: Wait for the build".into()),
                AgentEvent::Background { id: "b1".into(), what: String::new(), ended: true }
            ]
        );
        // Its guess at what the user writes next comes after the turn, and is only passed on.
        assert_eq!(
            mapper.map(sdk::Event::PromptSuggestion("Run the tests".into())),
            [AgentEvent::Suggestion("Run the tests".into())]
        );
        // Claude Code says it runs again before the model answers (an older one does not: the answer starts it).
        assert_eq!(mapper.map(sdk::Event::SessionState("running".into())), [AgentEvent::Working]);
        assert_eq!(mapper.map(message_start(None)), [AgentEvent::ReplyStarted]);
        assert_eq!(
            mapper.map(sdk::Event::ThinkingStarted { parent_tool_use_id: None }),
            [AgentEvent::Status("Thinking…".into())]
        );
        let thought =
            mapper.map(sdk::Event::ThinkingDelta { text: "The build passed.".into(), parent_tool_use_id: None });
        assert_eq!(thought, [AgentEvent::Status(String::new()), AgentEvent::Thinking("The build passed.".into())]);
        // A subagent's message is not the agent's turn.
        mapper.map(result(false, None, 0.0));
        assert!(mapper.map(message_start(Some("a1"))).is_empty());
        // A task that ends during a turn is part of it: no line.
        mapper.map(message_start(None));
        mapper.map(task(sdk::TaskState::Started, "Run the tests"));
        let ended = mapper.map(task(sdk::TaskState::Failed, ""));
        assert!(ended.iter().all(|event| matches!(event, AgentEvent::Background { ended: true, .. })), "{ended:?}");
    }

    #[test]
    fn subagents_limits_and_compaction_are_mapped() {
        let mut mapper = Mapper::default();
        // The agent starts a subagent, which speaks and calls a tool of its own.
        let started = mapper.map(said(None, vec![call("a1", "Agent")]));
        assert!(matches!(&started[..], [AgentEvent::ReplyStarted, AgentEvent::ToolCall(tool)] if tool.id == "a1"));
        let inner = mapper.map(said(Some("a1"), vec![sdk::Block::Text("Looking.".into()), call("g1", "Glob")]));
        assert!(matches!(&inner[..], [
            AgentEvent::Sub { parent, event: first },
            AgentEvent::Sub { event: second, .. },
        ] if parent == "a1" && **first == AgentEvent::Text("Looking.".into()) && matches!(&**second, AgentEvent::ToolCall(tool) if tool.id == "g1")));
        let result = sdk::Block::ToolResult { tool_use_id: "g1".into(), content: "hello.txt".into(), is_error: false };
        let answered = mapper.map(user(Some("a1"), result));
        assert!(matches!(&answered[..], [AgentEvent::ToolResult { id, .. }] if id == "g1"));

        let task = sdk::Task {
            tool_use_id: "a1".into(),
            state: sdk::TaskState::Running,
            description: "Finding *".into(),
            tool_uses: 1,
            ..sdk::Task::default()
        };
        // Its news says what it does, and that it is at work.
        assert_eq!(
            mapper.map(sdk::Event::Task(task.clone())),
            [
                AgentEvent::Activity { id: "a1".into(), text: "Finding * · 1 tool call".into() },
                AgentEvent::Subagents(vec!["a1".into()])
            ]
        );
        let done = sdk::Task {
            state: sdk::TaskState::Completed,
            tool_uses: 3,
            total_tokens: 28_841,
            duration_ms: 3_100,
            ..task
        };
        assert_eq!(activity(&done), "Done · 3 tool calls · 28.8k tokens · 3s");
        let failed = sdk::Task { state: sdk::TaskState::Failed, tool_uses: 0, total_tokens: 0, ..done };
        assert_eq!(activity(&failed), "Failed", "no row of zeros when the end came without numbers");

        let window =
            sdk::RateWindow { name: "five_hour".into(), utilization: 0.1, resets_at: 9, status: "allowed".into() };
        let limit =
            sdk::RateLimit { status: "allowed".into(), kind: "five_hour".into(), resets_at: 9, windows: vec![window] };
        let limits = mapper.map(sdk::Event::RateLimit(limit));
        assert!(
            matches!(&limits[..], [AgentEvent::Limits(limits)] if limits.windows[0].name == "five_hour" && limits.resets == 9)
        );

        // The limit is hit: Claude Code names the window and when it lifts, not how full it is.
        let hit =
            sdk::RateLimit { status: "rejected".into(), kind: "five_hour".into(), resets_at: 99, windows: vec![] };
        let hit = mapper.map(sdk::Event::RateLimit(hit));
        let [AgentEvent::Limits(hit)] = &hit[..] else { panic!("limits") };
        assert_eq!(
            hit.windows,
            [LimitWindow { name: "five_hour".into(), used: 1.0, resets: 99, label: String::new() }]
        );
        // Named with a stale number, it is full all the same.
        let stale =
            sdk::RateWindow { name: "seven_day".into(), utilization: 0.97, resets_at: 7, status: String::new() };
        let hit =
            sdk::RateLimit { status: "rejected".into(), kind: "seven_day".into(), resets_at: 99, windows: vec![stale] };
        let hit = mapper.map(sdk::Event::RateLimit(hit));
        let [AgentEvent::Limits(hit)] = &hit[..] else { panic!("limits") };
        assert_eq!(hit.windows, [LimitWindow { name: "seven_day".into(), used: 1.0, resets: 7, label: String::new() }]);

        assert_eq!(mapper.map(sdk::Event::Status(Some("compacting".into()))).len(), 1);
        let compacted = mapper.map(sdk::Event::Compacted { pre_tokens: 39_577, post_tokens: 11_092 });
        assert_eq!(
            compacted,
            [
                AgentEvent::Compacted,
                AgentEvent::Note("Earlier messages were summarised to make room · 39.6k → 11.1k tokens".into())
            ]
        );
        // The summary Claude Code replays to itself is not the user's message, nor a tool result.
        let replay = user(None, sdk::Block::Text("This session is being continued".into()));
        assert!(mapper.map(replay).is_empty());
    }

    fn result(is_error: bool, text: Option<&str>, total: f64) -> sdk::Event {
        sdk::Event::Result(sdk::TurnResult {
            subtype: if is_error { "error_during_execution" } else { "success" }.into(),
            is_error,
            result: text.map(str::to_owned),
            session_id: "s".into(),
            total_cost_usd: Some(total),
            usage: sdk::Usage { output_tokens: 9, ..sdk::Usage::default() },
            context_window: 200_000,
            model_usage: Vec::new(),
            queued_turn_count: 0,
        })
    }

    /// A turn's end at which the binary counts `models` for the session: each a name, the uncached
    /// input, the cache's read and written, the output and the cost.
    fn counting(models: &[(&str, [u64; 4], f64)]) -> sdk::Event {
        let sdk::Event::Result(mut result) = result(false, Some("Done."), 0.0) else { unreachable!() };
        result.total_cost_usd = Some(models.iter().map(|(_, _, cost)| cost).sum());
        result.model_usage = models
            .iter()
            .map(|(model, [input, read, written, output], cost)| sdk::ModelUsage {
                model: (*model).into(),
                input_tokens: *input,
                output_tokens: *output,
                cache_read_input_tokens: *read,
                cache_creation_input_tokens: *written,
                cost_usd: *cost,
            })
            .collect();
        sdk::Event::Result(result)
    }

    fn spent_of(events: &[AgentEvent]) -> (Vec<(String, [u64; 4])>, f64, usize) {
        let said = events.iter().find_map(|event| match event {
            AgentEvent::Spent { turn, total } => Some((turn.clone(), total.len())),
            _ => None,
        });
        let (turn, total) = said.unwrap_or_default();
        let cost = events.iter().find_map(|event| match event {
            AgentEvent::ReplyEnded { cost, .. } => Some(*cost),
            _ => None,
        });
        let count = |spent: &Spent| {
            let used = spent.usage;
            (spent.model.clone(), [used.input_tokens, used.cached_tokens, used.cache_write_tokens, used.output_tokens])
        };
        (turn.iter().map(count).collect(), cost.unwrap_or(0.0), total)
    }

    #[test]
    fn a_turn_used_what_the_binary_counted_since_the_turn_before() {
        // A conversation the binary starts: nothing was counted before its first turn.
        let mut mapper = Mapper { metered: Some(Vec::new()), ..Mapper::default() };
        let first = mapper.map(counting(&[("opus", [2, 0, 24_904, 4], 0.5)]));
        assert_eq!(spent_of(&first), (vec![("opus".into(), [24_906, 0, 24_904, 4])], 0.5, 1));
        // The next one read the cache many times over, and a subagent of another model worked for it.
        let second =
            mapper.map(counting(&[("haiku", [2, 0, 21_339, 4], 0.25), ("opus", [6, 43_367, 40_106, 223], 1.0)]));
        let both = vec![("haiku".into(), [21_341, 0, 21_339, 4]), ("opus".into(), [58_573, 43_367, 15_202, 219])];
        assert_eq!(spent_of(&second), (both, 0.75, 2));
        // A turn nothing was counted for (a command) used nothing, and says only the totals again.
        let idle = mapper.map(counting(&[("haiku", [2, 0, 21_339, 4], 0.25), ("opus", [6, 43_367, 40_106, 223], 1.0)]));
        assert_eq!(spent_of(&idle), (Vec::new(), 0.0, 2));
    }

    #[test]
    fn a_count_the_binary_took_up_from_an_older_one_is_not_counted_again() {
        let kept = |input: u64| Spent { model: "opus".into(), usage: Usage::new(input, 1_000), cost: 300.0 };
        let request = |id: &str, read: u64, wrote: u64| sdk::Event::Assistant {
            id: id.into(),
            uuid: String::new(),
            blocks: Vec::new(),
            model: "opus".into(),
            parent_tool_use_id: None,
            usage: sdk::Usage { cache_read_input_tokens: read, output_tokens: wrote, ..sdk::Usage::default() },
            error: None,
        };
        let opus = |read: u64, wrote: u64| vec![("opus".to_owned(), [read, read, 0, wrote])];
        // The app last heard 900 million; the binary that was started again goes on from 600 it had kept.
        let mut mapper = Mapper { metered: Some(vec![kept(900_000_000)]), total: 300.0, ..Mapper::default() };
        mapper.map(request("m1", 1_000_000, 20));
        mapper.map(request("m2", 2_000_000, 30));
        let first = mapper.map(counting(&[("opus", [0, 603_000_000, 0, 1_000], 201.0)]));
        let (turn, cost, _) = spent_of(&first);
        assert_eq!(turn, opus(3_000_000, 50), "the turn's requests, not the session's all over again");
        assert!((0.9..1.1).contains(&cost), "about its share of the session's cost: {cost}");
        // The turns after it are what was added to that count again.
        mapper.map(request("m3", 1_000_000, 5));
        let next = mapper.map(counting(&[("opus", [0, 604_500_000, 0, 1_010], 201.5)]));
        assert_eq!(spent_of(&next), (opus(1_500_000, 10), 0.5, 1));

        // A turn longer than what the binary had forgotten: the count grew, but by too little.
        let mut mapper = Mapper { metered: Some(vec![kept(900_000_000)]), total: 300.0, ..Mapper::default() };
        mapper.map(request("m1", 50_000_000, 400));
        let long = mapper.map(counting(&[("opus", [900_000_000, 10_000_000, 0, 1_400], 303.0)]));
        assert_eq!(spent_of(&long).0, opus(50_000_000, 400));

        // A count that did start from nothing says what the messages say.
        let mut mapper = Mapper { metered: Some(vec![kept(900_000_000)]), total: 300.0, ..Mapper::default() };
        mapper.map(request("m1", 10, 3));
        let over = mapper.map(counting(&[("opus", [0, 10, 0, 3], 0.125)]));
        assert_eq!(spent_of(&over), (opus(10, 3), 0.125, 1));
    }

    #[test]
    fn a_session_taken_up_goes_on_from_what_was_counted_for_it() {
        let kept = Spent { model: "opus".into(), usage: Usage::new(1_000, 100), cost: 2.0 };
        let mut mapper = Mapper { metered: Some(vec![kept]), total: 2.0, ..Mapper::default() };
        let turn = mapper.map(counting(&[("opus", [1_000, 500, 0, 130], 2.5)]));
        assert_eq!(spent_of(&turn), (vec![("opus".into(), [500, 500, 0, 30])], 0.5, 1));

        // One saved before the totals were kept: its first turn is known by its own requests alone,
        // never by all the binary counted before it; the turns after it by what was added.
        let mut mapper = Mapper { total: 2.0, model: "opus".into(), ..Mapper::default() };
        let sdk::Event::Result(mut first) = counting(&[("opus", [9_000, 80_000, 500, 900], 2.25)]) else {
            unreachable!()
        };
        first.usage = sdk::Usage {
            input_tokens: 4,
            output_tokens: 9,
            cache_read_input_tokens: 30,
            cache_creation_input_tokens: 2,
            cache_ttl: 0,
        };
        let first = mapper.map(sdk::Event::Result(first));
        assert_eq!(spent_of(&first), (vec![("opus".into(), [36, 30, 2, 9])], 0.25, 1));
        let next = mapper.map(counting(&[("opus", [9_001, 80_100, 500, 905], 2.5)]));
        assert_eq!(spent_of(&next), (vec![("opus".into(), [101, 100, 0, 5])], 0.25, 1));
    }

    /// The start of a message that says nothing of itself yet.
    fn message_start(parent: Option<&str>) -> sdk::Event {
        sdk::Event::MessageStart {
            id: String::new(),
            model: String::new(),
            usage: sdk::Usage::default(),
            parent_tool_use_id: parent.map(str::to_owned),
        }
    }

    fn assistant(blocks: Vec<sdk::Block>) -> sdk::Event {
        let usage = sdk::Usage {
            input_tokens: 2,
            output_tokens: 1,
            cache_read_input_tokens: 30,
            cache_creation_input_tokens: 4,
            cache_ttl: 0,
        };
        sdk::Event::Assistant {
            id: String::new(),
            uuid: String::new(),
            blocks,
            model: "claude-x".into(),
            parent_tool_use_id: None,
            usage,
            error: None,
        }
    }

    #[test]
    fn a_reply_says_until_when_the_conversation_stays_cached() {
        let mut mapper = Mapper::default();
        let reply = |read: u64, cache_ttl: u64, parent: Option<&str>| sdk::Event::Assistant {
            id: String::new(),
            uuid: String::new(),
            blocks: Vec::new(),
            model: "claude-x".into(),
            parent_tool_use_id: parent.map(str::to_owned),
            usage: sdk::Usage { cache_read_input_tokens: read, cache_ttl, ..sdk::Usage::default() },
            error: None,
        };
        let until = |events: Vec<AgentEvent>| {
            events.iter().find_map(|event| if let AgentEvent::Cached(until) = event { Some(*until) } else { None })
        };
        let now = crate::session::unix_now();
        // Until a reply says how long the account's cache keeps things, nothing is claimed.
        assert_eq!(until(mapper.map(reply(500, 0, None))), None);
        // One that wrote to it says so: an hour here.
        let hour = until(mapper.map(reply(500, 3600, None))).expect("an hour from now");
        assert!((now + 3600..=now + 3605).contains(&hour), "{hour}");
        // A later one that only read it keeps it as long again.
        assert!(until(mapper.map(reply(900, 0, None))).is_some_and(|until| until >= hour));
        // A request that touched no cache (one refused, say) keeps nothing; a subagent's is its own.
        assert_eq!(until(mapper.map(reply(0, 0, None))), None);
        assert_eq!(until(mapper.map(reply(900, 300, Some("agent-1")))), None);
        let minutes = until(mapper.map(reply(900, 300, None))).expect("five minutes from now");
        assert!(minutes < hour);
    }

    #[test]
    fn a_streamed_turn_is_one_reply_shown_once() {
        let mut mapper = Mapper { total: 1.0, ..Mapper::default() };
        let delta = |text: &str| sdk::Event::TextDelta { text: text.into(), parent_tool_use_id: None };
        assert_eq!(mapper.map(delta("Hel")), [AgentEvent::ReplyStarted, AgentEvent::Text("Hel".into())]);
        assert_eq!(mapper.map(delta("lo")), [AgentEvent::Text("lo".into())]);
        // Already streamed: the message only says what its request counts.
        let counted = Usage { input_tokens: 36, output_tokens: 1, cached_tokens: 30, cache_write_tokens: 4 };
        let so_far = vec![Spent { model: "claude-x".into(), usage: counted, cost: 0.0 }];
        assert_eq!(
            mapper.map(assistant(vec![sdk::Block::Text("Hello".into())])),
            [AgentEvent::Spending { context: counted, turn: so_far }]
        );
        let call = sdk::Block::ToolUse { id: "t".into(), name: "Read".into(), input: json!({ "file_path": "a" }) };
        let called = mapper.map(assistant(vec![call]));
        assert!(
            matches!(&called[0], AgentEvent::ToolCall(call) if call.name == "Read" && call.input.contains("file_path"))
        );
        let answered = sdk::Block::ToolResult { tool_use_id: "t".into(), content: "x".into(), is_error: false };
        let answered = mapper.map(user(None, answered));
        assert_eq!(answered, [AgentEvent::ToolResult { id: "t".into(), output: "x".into(), is_error: false }]);
        // A message that did not stream is shown from its blocks.
        assert_eq!(mapper.map(assistant(vec![sdk::Block::Text("Done.".into())])), [AgentEvent::Text("Done.".into())]);

        let ended = mapper.map(result(false, Some("Done."), 1.25));
        // A binary that counts no models: the turn's own requests are what it used.
        let own = Spent { model: "claude-x".into(), usage: Usage::new(0, 9), cost: 0.25 };
        assert_eq!(ended[0], AgentEvent::Spent { turn: vec![own], total: Vec::new() });
        let AgentEvent::ReplyEnded { usage, cost, problem, model, .. } = &ended[1] else { panic!("the reply ends") };
        assert_eq!((usage.input_tokens, usage.output_tokens, usage.cached_tokens), (36, 9, 30));
        assert!((cost - 0.25).abs() < 1e-9 && problem.is_empty() && model == "claude-x");
        assert_eq!(ended.last(), Some(&AgentEvent::TurnEnded { problem: None }));
        // The next turn starts a new reply.
        assert_eq!(mapper.map(delta("x"))[0], AgentEvent::ReplyStarted);
    }

    /// What a turn used so far: how full the context is (in, out), and each model's tokens in and out.
    type SoFar = ((u64, u64), Vec<(String, u64, u64)>);

    /// What the events say the turn used so far.
    fn so_far(events: &[AgentEvent]) -> Option<SoFar> {
        events.iter().find_map(|event| match event {
            AgentEvent::Spending { context, turn } => {
                let by_model =
                    |spent: &Spent| (spent.model.clone(), spent.usage.input_tokens, spent.usage.output_tokens);
                Some(((context.input_tokens, context.output_tokens), turn.iter().map(by_model).collect()))
            }
            _ => None,
        })
    }

    #[test]
    fn what_a_turn_uses_shows_as_its_messages_come() {
        let counts = |input, read, output| sdk::Usage {
            input_tokens: input,
            output_tokens: output,
            cache_read_input_tokens: read,
            ..sdk::Usage::default()
        };
        let start = |id: &str, model: &str, usage| sdk::Event::MessageStart {
            id: id.into(),
            model: model.into(),
            usage,
            parent_tool_use_id: None,
        };
        let piece = |id: &str, model: &str, parent: Option<&str>, usage| sdk::Event::Assistant {
            id: id.into(),
            uuid: String::new(),
            blocks: vec![sdk::Block::Text("…".into())],
            model: model.into(),
            parent_tool_use_id: parent.map(str::to_owned),
            usage,
            error: None,
        };
        let end = |parent: Option<&str>, usage| sdk::Event::MessageDelta {
            usage,
            parent_tool_use_id: parent.map(str::to_owned),
        };
        let mut mapper = Mapper { metered: Some(Vec::new()), ..Mapper::default() };

        // A request starts: its prompt is counted at once, long before the turn ends.
        let first = mapper.map(start("m1", "opus", counts(10, 90, 1)));
        assert_eq!(first[0], AgentEvent::ReplyStarted);
        assert_eq!(so_far(&first), Some(((100, 1), vec![("opus".into(), 100, 1)])));
        // Every piece of the message says the same counts again: it is one request.
        for _ in 0..3 {
            assert_eq!(so_far(&mapper.map(piece("m1", "opus", None, counts(10, 90, 1)))), None);
        }
        // Its end says what it wrote, and nothing of its prompt.
        let ended = mapper.map(end(None, counts(0, 0, 40)));
        assert_eq!(so_far(&ended), Some(((100, 40), vec![("opus".into(), 100, 40)])));
        // The next request is added to it; the context is as full as the latest one.
        let second = mapper.map(start("m2", "opus", counts(5, 150, 1)));
        assert_eq!(so_far(&second), Some(((155, 1), vec![("opus".into(), 255, 41)])));
        // A subagent's requests are the turn's too, by their own model: the context stays the agent's.
        let sub = mapper.map(piece("s1", "haiku", Some("a1"), counts(20, 0, 7)));
        assert_eq!(so_far(&sub), Some(((155, 1), vec![("haiku".into(), 20, 7), ("opus".into(), 255, 41)])));
        let sub = mapper.map(piece("s2", "haiku", Some("a1"), counts(30, 0, 2)));
        assert_eq!(so_far(&sub), Some(((155, 1), vec![("haiku".into(), 50, 9), ("opus".into(), 255, 41)])));
        // The end of a message whose start was never seen names no model: it waits for the turn's end.
        assert_eq!(so_far(&mapper.map(end(Some("a2"), counts(0, 0, 9)))), None);

        // The turn's end counts it for good, as the binary does, and the next turn starts from nothing.
        let done = mapper.map(counting(&[("haiku", [50, 0, 0, 9], 0.0), ("opus", [15, 240, 0, 60], 0.0)]));
        assert_eq!(so_far(&done), None);
        assert_eq!(spent_of(&done).0, [("haiku".to_owned(), [50, 0, 0, 9]), ("opus".to_owned(), [255, 240, 0, 60])]);
        let next = mapper.map(start("m3", "opus", counts(1, 200, 1)));
        assert_eq!(so_far(&next), Some(((201, 1), vec![("opus".into(), 201, 1)])));

        // A process that dies says no end: what its messages counted is what the turn used.
        let closed = mapper.map(sdk::Event::Closed { exit_code: Some(1), error: None });
        assert_eq!(spent_of(&closed).0, [("opus".to_owned(), [201, 200, 0, 1])]);
        let context = closed.iter().find_map(|event| match event {
            AgentEvent::ReplyEnded { usage, model, .. } => Some((usage.input_tokens, model.as_str())),
            _ => None,
        });
        assert_eq!(context, Some((201, "opus")));
        // And one that dies before any message counted says nothing was used.
        mapper.map(sdk::Event::TextDelta { text: "x".into(), parent_tool_use_id: None });
        let closed = mapper.map(sdk::Event::Closed { exit_code: Some(1), error: None });
        assert!(closed.iter().all(|event| !matches!(event, AgentEvent::Spent { .. })));
        assert!(closed.iter().any(|event| matches!(event, AgentEvent::ReplyEnded { usage, .. } if usage.is_empty())));
    }

    #[test]
    fn a_turn_that_finished_has_not_failed_for_being_marked() {
        let marked = |text: &str, subtype: &str| {
            let sdk::Event::Result(mut result) = result(true, Some(text), 0.0) else { unreachable!() };
            result.subtype = subtype.into();
            sdk::Event::Result(result)
        };
        let problem = |events: &[AgentEvent]| match events.last() {
            Some(AgentEvent::TurnEnded { problem }) => problem.clone(),
            other => panic!("no end: {other:?}"),
        };
        let words = |text: &str| said(None, vec![sdk::Block::Text(text.into())]);
        let mut mapper = Mapper::default();

        // Auto mode left calls unchecked: Claude Code marks the turn, which ends with the model's own
        // last words. They are in the reply, and are no problem to show under it once more.
        let answer = "The CRM is built.\n\n- Quotes work";
        let _ = mapper.map(said(None, vec![call("t", "Bash")]));
        let _ = mapper.map(words(answer));
        let ended = mapper.map(marked(answer, "success"));
        assert_eq!(problem(&ended), None);
        assert!(ended.iter().all(|event| !matches!(event, AgentEvent::Text(_))), "said once: {ended:?}");
        assert!(
            ended.iter().any(|event| matches!(event, AgentEvent::ReplyEnded { problem, .. } if problem.is_empty()))
        );

        // Claude Code's own line on a request that failed is the problem, whatever the model said
        // before it, and whether or not the line says what kind of failure it is.
        let line = "API Error: 529 Overloaded";
        let failed = |error: Option<&str>| sdk::Event::Assistant {
            id: String::new(),
            uuid: String::new(),
            blocks: vec![sdk::Block::Text(line.into())],
            model: SYNTHETIC.into(),
            parent_tool_use_id: None,
            usage: sdk::Usage::default(),
            error: error.map(str::to_owned),
        };
        for error in [Some("server_error"), None] {
            let _ = mapper.map(words(answer));
            let _ = mapper.map(failed(error));
            assert_eq!(problem(&mapper.map(marked(line, "success"))), Some(line.to_owned()));
        }
        // So is one the stream never showed as a message.
        let _ = mapper.map(words(answer));
        assert_eq!(problem(&mapper.map(marked(line, "success"))), Some(line.to_owned()));

        // A turn cut short says why, not its last words again.
        let _ = mapper.map(words(answer));
        let cut = problem(&mapper.map(marked(answer, "error_max_turns")));
        assert!(cut.is_some_and(|why| why.contains("error_max_turns") && !why.contains("CRM")));
        // And what one turn said is not the next one's.
        let _ = mapper.map(said(None, vec![call("t2", "Bash")]));
        assert_eq!(problem(&mapper.map(marked(answer, "success"))), Some(answer.to_owned()));
    }

    #[test]
    fn the_context_after_a_turn_is_what_its_last_request_used() {
        let counts = |input, output| sdk::Usage { input_tokens: input, output_tokens: output, ..sdk::Usage::default() };
        let start = |id: &str, usage| sdk::Event::MessageStart {
            id: id.into(),
            model: "opus".into(),
            usage,
            parent_tool_use_id: None,
        };
        let end = |usage| sdk::Event::MessageDelta { usage, parent_tool_use_id: None };
        let ended = |wrote: u64| {
            let sdk::Event::Result(mut result) = result(false, Some("Done."), 0.0) else { unreachable!() };
            result.usage.output_tokens = wrote;
            sdk::Event::Result(result)
        };
        let context = |events: &[AgentEvent]| {
            events.iter().find_map(|event| match event {
                AgentEvent::ReplyEnded { usage, .. } => Some((usage.input_tokens, usage.output_tokens)),
                _ => None,
            })
        };
        let mut mapper = Mapper::default();

        // Three requests that each wrote: the turn wrote 3030 tokens, and the context holds the last
        // request's 30 beside its prompt. (A turn of hours wrote a million, and holds no more for it.)
        for (id, prompt, wrote) in [("m1", 100, 1000), ("m2", 1200, 2000), ("m3", 3300, 30)] {
            let _ = mapper.map(start(id, counts(prompt, 1)));
            let _ = mapper.map(end(counts(0, wrote)));
        }
        assert_eq!(context(&mapper.map(ended(3030))), Some((3300, 30)));
        // The last request's own count never came: it wrote what the turn did less the ones before it.
        let _ = mapper.map(start("n1", counts(3400, 1)));
        let _ = mapper.map(end(counts(0, 500)));
        let _ = mapper.map(start("n2", counts(4000, 1)));
        assert_eq!(context(&mapper.map(ended(540))), Some((4000, 40)));
        // A binary that counts nothing at a turn's end: what the request's messages said.
        let _ = mapper.map(start("o1", counts(4100, 1)));
        let _ = mapper.map(end(counts(0, 25)));
        assert_eq!(context(&mapper.map(ended(0))), Some((4100, 25)));
    }

    #[test]
    fn silent_and_failed_turns_still_say_something() {
        let mut mapper = Mapper::default();
        let quiet = mapper.map(result(false, Some("Compacted."), 0.0));
        assert_eq!(quiet[..2], [AgentEvent::ReplyStarted, AgentEvent::Text("Compacted.".into())]);
        // And so does the one after it: what a turn showed is not the next one's.
        let again = mapper.map(result(false, Some("Compacted again."), 0.0));
        assert_eq!(again[..2], [AgentEvent::ReplyStarted, AgentEvent::Text("Compacted again.".into())]);
        let failed = mapper.map(result(true, None, 0.0));
        assert!(
            matches!(failed.last(), Some(AgentEvent::TurnEnded { problem: Some(text) }) if text.contains("error_during_execution"))
        );
        // Claude Code's own line on a refused request says the limit stopped the turn; other errors pass by.
        let refused = |error: &str| sdk::Event::Assistant {
            id: String::new(),
            uuid: String::new(),
            blocks: vec![sdk::Block::Text("You've hit your limit · resets 7pm".into())],
            model: SYNTHETIC.into(),
            parent_tool_use_id: None,
            usage: sdk::Usage::default(),
            error: Some(error.into()),
        };
        assert_eq!(mapper.map(refused("rate_limit")).last(), Some(&AgentEvent::LimitReached));
        assert_eq!(mapper.map(refused("server_error")).last(), Some(&AgentEvent::Status("server_error".into())));
        let _ = mapper.map(result(true, Some("You've hit your limit · resets 7pm"), 0.0));

        // A subagent's words stream into its own call, and its whole message does not repeat them.
        let inner = sdk::Event::TextDelta { text: "inner".into(), parent_tool_use_id: Some("t".into()) };
        let sub = |event| AgentEvent::Sub { parent: "t".into(), event: Box::new(event) };
        assert_eq!(mapper.map(inner), [sub(AgentEvent::Text("inner".into()))]);
        let whole = |text: &str| said(Some("t"), vec![sdk::Block::Text(text.into())]);
        assert!(mapper.map(whole("inner")).is_empty(), "already streamed");
        assert_eq!(mapper.map(whole("Next.")), [sub(AgentEvent::Text("Next.".into()))], "this one did not stream");
        let _ = mapper.map(sdk::Event::TextDelta { text: "x".into(), parent_tool_use_id: None });
        let closed = mapper.map(sdk::Event::Closed { exit_code: Some(1), error: None });
        assert!(matches!(&closed[1], AgentEvent::TurnEnded { problem: Some(text) } if text.contains("exit code 1")));
        assert_eq!(closed[2], AgentEvent::Disconnected(Some("exit code 1".into())));
        assert_eq!(
            mapper.map(sdk::Event::Closed { exit_code: Some(0), error: None }),
            [AgentEvent::Disconnected(None)]
        );
    }

    #[test]
    fn a_turn_to_come_is_told_only_of_what_still_waits() {
        let queued = |dropped: bool, by: Sender| {
            let mut mapper = Mapper::default();
            let message = FollowUp { id: "18e6a58ab5fe8230".into(), text: "Go on".into(), by, ..FollowUp::default() };
            mapper.follow_ups.lock().unwrap().insert(wire_uuid(&message.id), Handed { message, dropped });
            let told = mapper.map(result(false, Some("Built."), 0.0));
            told.iter().any(|event| matches!(event, AgentEvent::Queued(1)))
        };
        // Claude Code counts only what a person typed; the lead's is counted here, unless a stop dropped it.
        assert!(queued(false, Sender::Lead));
        assert!(!queued(true, Sender::Lead) && !queued(false, Sender::User));
    }

    #[test]
    fn follow_ups_are_reported_when_claude_code_takes_them_in() {
        // As Claude Code 2.1.322 does it: the replay comes right after the tool results it follows.
        let mut mapper = Mapper::default();
        let follow_up = |id: &str, text: &str| FollowUp { id: id.into(), text: text.into(), ..FollowUp::default() };
        for message in
            [follow_up("18e6a58ab5fe8230", "Also run the tests."), follow_up("18e6a58ab5fe8231", "Then stop.")]
        {
            let uuid = wire_uuid(&message.id);
            mapper.follow_ups.lock().unwrap().insert(uuid, Handed { message, dropped: false });
        }
        let replayed = |uuid: &str, text: &str| sdk::Event::User {
            blocks: vec![sdk::Block::Text(text.into())],
            parent_tool_use_id: None,
            uuid: uuid.into(),
            replay: true,
        };
        let _ = mapper.map(said(None, vec![call("t", "Bash")]));
        // The prompt that started the turn is replayed too, and is not a follow-up.
        assert!(mapper.map(replayed("11111111-1111-4111-8111-111111111111", "Build it.")).is_empty());
        let taken = mapper.map(replayed(&wire_uuid("18e6a58ab5fe8230"), "Also run the tests."));
        assert_eq!(
            taken,
            [AgentEvent::FollowUp {
                id: "18e6a58ab5fe8230".into(),
                text: "Also run the tests.".into(),
                note: String::new(),
                files: Vec::new(),
                by: Sender::User,
            }]
        );
        assert!(mapper.map(replayed(&wire_uuid("18e6a58ab5fe8230"), "Also run the tests.")).is_empty(), "once");
        // The turn ends with one still waiting: Claude Code answers it next, in a turn of its own.
        let mut ended = result(false, Some("Built."), 0.0);
        if let sdk::Event::Result(result) = &mut ended {
            result.queued_turn_count = 1;
        }
        let ended = mapper.map(ended);
        assert_eq!(ended[ended.len() - 2..], [AgentEvent::Queued(1), AgentEvent::TurnEnded { problem: None }]);
        let next = mapper.map(replayed(&wire_uuid("18e6a58ab5fe8231"), "Then stop."));
        assert!(matches!(&next[..], [AgentEvent::FollowUp { id, .. }] if id == "18e6a58ab5fe8231"));
        assert_eq!(
            mapper.map(sdk::Event::TextDelta { text: "OK".into(), parent_tool_use_id: None })[0],
            AgentEvent::ReplyStarted
        );

        // The id Claude Code is given is a UUID, the same for the same follow-up, another for another.
        assert_eq!(wire_uuid("18e6a58ab5fe8230"), "00000000-0000-4001-88e6-a58ab5fe8230");
        assert_ne!(wire_uuid("18e6a58ab5fe8231"), wire_uuid("18e6a58ab5fe8230"));
        // Whatever the id holds, the shape stays a UUID's.
        for id in ["", "x-?", &"f".repeat(64)] {
            assert_eq!(wire_uuid(id).split('-').map(str::len).collect::<Vec<_>>(), [8, 4, 4, 4, 12]);
        }
    }

    #[test]
    fn options_follow_the_agent_account_and_session() {
        let agent =
            Agent { model: " opus ".into(), autonomy: Autonomy::ReadOnly, memory: false, ..Agent::new("Scout") };
        let own = Connection::claude_agent();
        let session = Session {
            workdir: "/work".into(),
            remote: "abc".into(),
            account: own.id.clone(),
            ..Session::new(&agent.id)
        };
        let options = options(&agent, &own, &session, &session.account_prompt(&agent).0);
        assert_eq!(
            (options.model.as_deref(), options.resume.as_deref(), options.effort),
            (Some("opus"), Some("abc"), None)
        );
        assert_eq!((options.permission_mode, options.ask_permissions), (Some(sdk::PermissionMode::DontAsk), false));
        assert_eq!(options.cwd.as_deref(), Some(std::path::Path::new("/work")));
        assert!(
            matches!(&options.system_prompt, sdk::SystemPrompt::Custom(text) if text.starts_with("You are Scout.") && text.contains("`/work`"))
        );
        assert!(options.env.is_empty(), "Claude Code's own account: its environment is left alone");
        assert_eq!(options.allowed_tools, TASK_TOOLS, "the task list's tools are asked for by name");

        // Another account runs in its own folder and cannot resume the first one's session.
        let work = Connection { id: "w".into(), config_dir: "/accounts/w".into(), ..Connection::claude_agent() };
        let other = super::options(&Agent { autonomy: Autonomy::Auto, ..agent }, &work, &session, "");
        assert_eq!(other.env, [("CLAUDE_CONFIG_DIR".to_owned(), "/accounts/w".to_owned())]);
        assert_eq!(
            (other.resume, other.permission_mode, other.ask_permissions),
            (None, Some(sdk::PermissionMode::Auto), true)
        );
    }

    #[test]
    fn a_forked_session_has_its_conversation_copied_and_cut() {
        let agent = Agent::new("Scout");
        let own = Connection::claude_agent();
        let at = "0b5e3a52-1c0e-4b7e-9a57-6f1f0e9f5c11";
        let fork = |at: &str| Session {
            remote: "abc".into(),
            account: own.id.clone(),
            fork: Some(crate::Fork { at: at.into() }),
            ..Session::new(&agent.id)
        };
        let cut = options(&agent, &own, &fork(at), "");
        assert_eq!((cut.resume.as_deref(), cut.fork_session, cut.resume_at.as_deref()), (Some("abc"), true, Some(at)));
        // All of it: copied, and cut nowhere.
        let whole = options(&agent, &own, &fork(""), "");
        assert_eq!((whole.fork_session, whole.resume_at), (true, None));
        // Another account never had that conversation: there is nothing of it to copy.
        let work = Connection { id: "w".into(), config_dir: "/accounts/w".into(), ..Connection::claude_agent() };
        let other = options(&agent, &work, &fork(at), "");
        assert_eq!((other.resume, other.fork_session, other.resume_at), (None, false, None));
        // A session that was not forked resumes its own.
        let plain = Session { fork: None, ..fork(at) };
        let resumed = options(&agent, &own, &plain, "");
        assert_eq!((resumed.resume.as_deref(), resumed.fork_session, resumed.resume_at), (Some("abc"), false, None));
    }

    #[test]
    fn a_message_says_where_the_conversation_stands_for_a_fork() {
        let mut mapper = Mapper::default();
        let piece = |uuid: &str, parent: Option<&str>| sdk::Event::Assistant {
            id: "msg".into(),
            uuid: uuid.into(),
            blocks: vec![sdk::Block::Text("Done.".into())],
            model: "m".into(),
            parent_tool_use_id: parent.map(str::to_owned),
            usage: sdk::Usage::default(),
            error: None,
        };
        let marks = |events: Vec<AgentEvent>| -> Vec<String> {
            events
                .into_iter()
                .filter_map(|event| if let AgentEvent::Mark(mark) = event { Some(mark) } else { None })
                .collect()
        };
        assert_eq!(marks(mapper.map(piece("u-1", None))), ["u-1"]);
        // A subagent's messages are in a record of its own; a message without an id marks nothing.
        assert!(marks(mapper.map(piece("u-2", Some("toolu_1")))).is_empty());
        assert!(marks(mapper.map(piece("", None))).is_empty());
        // The reply keeps the latest: where a fork made after it is cut.
        let mut session = Session::new("a");
        session.prompt("hi", "");
        for event in [AgentEvent::Text("Do".into()), AgentEvent::Mark("u-1".into()), AgentEvent::Mark("u-3".into())] {
            session.apply(&event);
        }
        assert!(matches!(session.entries.last(), Some(crate::Entry::Reply(reply)) if reply.mark == "u-3"));
    }

    #[test]
    fn a_fallback_is_said_and_the_session_goes_on_with_its_model() {
        let mut mapper = Mapper::default();
        *mapper.tuned.lock().unwrap() = tuning("opus", "high");
        let out = mapper.map(sdk::Event::RefusalFallback {
            original_model: "claude-opus-5-5".into(),
            fallback_model: "claude-opus-4-8".into(),
            whole_session: true,
        });
        assert_eq!(
            out,
            [
                AgentEvent::Note(
                    "Opus 5.5 declined this request, so Opus 4.8 answered it and goes on with the session".into()
                ),
                AgentEvent::Model("claude-opus-4-8".into()),
            ]
        );
        assert_eq!(
            *mapper.tuned.lock().unwrap(),
            ("claude-opus-4-8".to_owned(), "high".to_owned()),
            "no change to make"
        );
        let local = mapper.map(sdk::Event::RefusalFallback {
            original_model: "claude-opus-5-5".into(),
            fallback_model: "claude-sonnet-5-5".into(),
            whole_session: false,
        });
        assert!(matches!(local.as_slice(), [AgentEvent::Note(note)] if note.contains("a subagent's request")));
        let refused = mapper.map(sdk::Event::Refused { model: "claude-fable-5-2".into() });
        assert_eq!(refused, [AgentEvent::Note("Fable 5.2 declined this request".into())]);
    }

    #[test]
    fn models_are_named_as_people_say_them() {
        for (id, name) in [
            ("claude-opus-4-8", "Opus 4.8"),
            ("claude-sonnet-5", "Sonnet 5"),
            ("claude-haiku-4-5-20251001", "Haiku 4.5"),
            ("claude-3-5-sonnet-20241022", "3.5 Sonnet"),
            ("gpt-5", "gpt-5"),
            ("claude-", "claude-"),
        ] {
            assert_eq!(model_name(id), name);
        }
    }

    #[test]
    fn an_mcp_servers_question_rides_on_a_card() {
        let mut mapper = Mapper::default();
        let asked = |request_id: &str, url: Option<&str>, schema: Value| sdk::Elicitation {
            request_id: request_id.into(),
            server: "github".into(),
            message: "Which repository?".into(),
            url: url.map(str::to_owned),
            schema,
            order: Vec::new(),
        };
        let form = json!({ "properties": { "repo": { "type": "string" } } });
        let out = mapper.map(sdk::Event::Elicitation(asked("e1", None, form)));
        let [AgentEvent::Permission(ask)] = out.as_slice() else { panic!("one card: {out:?}") };
        assert_eq!((ask.id.as_str(), ask.tool.as_str(), ask.from.as_str()), ("e1", QUESTION_TOOL, "github"));
        assert!(ask.input.contains("Which repository?"), "{}", ask.input);

        let out = mapper.map(sdk::Event::Elicitation(asked("e2", Some("https://github.com/login"), Value::Null)));
        let [AgentEvent::Permission(page)] = out.as_slice() else { panic!("one card") };
        assert_eq!((page.link.as_str(), page.reason.as_str()), ("https://github.com/login", "Which repository?"));
        assert!(!page.always, "a page is opened once");

        let out = mapper.map(sdk::Event::Elicitation(asked("e3", None, json!({ "properties": {} }))));
        let [AgentEvent::Permission(go)] = out.as_slice() else { panic!("one card") };
        assert_eq!(
            (go.tool.as_str(), go.summary.as_str(), go.link.as_str()),
            ("your go-ahead", "Which repository?", "")
        );

        let waiting = mapper.elicitations.lock().unwrap();
        assert!(waiting["e1"].is_some() && waiting["e2"].is_none() && waiting["e3"].is_none());
        drop(waiting);
        mapper.map(sdk::Event::PermissionCancelled { request_id: "e1".into() });
        assert!(!mapper.elicitations.lock().unwrap().contains_key("e1"), "withdrawn: no answer is kept for it");
    }

    #[test]
    fn denials_tasks_commands_and_lost_writes() {
        let mut mapper = Mapper::default();
        let denied = mapper.map(sdk::Event::PermissionDenied {
            tool_use_id: "toolu_1".into(),
            tool_name: "Bash".into(),
            reason: None,
        });
        assert_eq!(denied, [AgentEvent::Denied("toolu_1".into())]);

        let task = |state| sdk::Task {
            tool_use_id: "toolu_2".into(),
            task_id: "t2".into(),
            state,
            task_type: "local_bash".into(),
            ..sdk::Task::default()
        };
        mapper.map(sdk::Event::Task(task(sdk::TaskState::Started)));
        assert_eq!(mapper.task_ids.lock().unwrap().get("toolu_2").map(String::as_str), Some("t2"));
        mapper.map(sdk::Event::Task(task(sdk::TaskState::Stopped)));
        assert!(mapper.task_ids.lock().unwrap().is_empty(), "an ended task is no longer stopped");

        let command = sdk::SlashCommand { name: "review".into(), description: "Review the diff\nin detail".into() };
        assert_eq!(
            mapper.map(sdk::Event::Commands(vec![command])),
            [AgentEvent::Commands(vec![("review".into(), "Review the diff".into())])]
        );

        let lost = mapper.map(sdk::Event::WritesLost { error_code: "ENOSPC".into(), transcript: true });
        assert!(matches!(lost.as_slice(), [AgentEvent::Warning(text)] if text.contains("the disk is full")));
    }
}

#[cfg(test)]
mod live {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    /// One real turn through the user's Claude Code installation: checks the
    /// flags this engine passes and the events it maps against the binary.
    /// It uses the owner's Claude usage, so it only runs when asked for:
    /// `cargo test -p atroxabot-core live -- --ignored`.
    #[test]
    #[ignore = "starts the real Claude Code binary and uses the owner's Claude usage"]
    fn a_real_turn_answers() {
        let dir = std::env::temp_dir().join(format!("atroxabot-live-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let agent = Agent {
            instructions: "Reply with exactly the word: pong".into(),
            autonomy: Autonomy::ReadOnly,
            memory: false,
            model: "haiku".into(),
            ..Agent::new("Echo")
        };
        let (events, inbox) = mpsc::channel();
        let session = Session { workdir: dir.display().to_string(), ..Session::new(&agent.id) };
        let own = Connection::claude_agent();
        let info = claude_info(&own).unwrap();
        assert!(!info.models.is_empty() && !info.version.is_empty(), "the binary says what it offers");
        let live =
            ClaudeAgent::connect(&agent, &own, &session, None, false, move |event| drop(events.send(event))).unwrap();
        live.send("ping", &[], Sender::User).unwrap();
        let (mut said, mut remote, mut ended) = (String::new(), String::new(), None);
        let (mut spent, mut counted, mut context) = (Vec::new(), Vec::new(), Usage::default());
        while ended.is_none() {
            match inbox.recv_timeout(Duration::from_secs(180)).expect("the turn ends in time") {
                AgentEvent::Text(text) => said.push_str(&text),
                AgentEvent::Remote(id) => remote = id,
                AgentEvent::Spent { turn, total } => (spent, counted) = (turn, total),
                AgentEvent::ReplyEnded { usage, .. } => context = usage,
                AgentEvent::TurnEnded { problem } => ended = Some(problem),
                AgentEvent::Disconnected(why) => panic!("the binary stopped: {why:?}"),
                _ => {}
            }
        }
        live.close();
        assert_eq!(ended, Some(None), "the turn ended well");
        assert!(said.to_lowercase().contains("pong"), "said {said:?}");
        assert!(!remote.is_empty(), "the session can be resumed");
        // The binary counts what every model used: of a conversation it started, the first turn used all of it.
        let used = spent.iter().fold(Usage::default(), |sum, spent| sum.plus(spent.usage));
        assert!(!spent.is_empty() && spent == counted, "the turn used {spent:?} of {counted:?}");
        assert!(used.input_tokens >= context.input_tokens && used.output_tokens > 0, "{used:?} against {context:?}");
        assert!(spent.iter().all(|spent| !spent.model.is_empty()), "every count names its model");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A session given to another agent goes on in the binary's own record of it, under the other's
    /// instructions: it knows what was said, and who it is now. Two small turns.
    #[test]
    #[ignore = "starts the real Claude Code binary and uses the owner's Claude usage"]
    fn a_real_session_goes_on_with_another_agent() {
        let dir = std::env::temp_dir().join(format!("atroxabot-given-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let named = |name: &str, how: &str| Agent {
            instructions: format!("Answer in one short sentence. Use no tools. {how}"),
            autonomy: Autonomy::ReadOnly,
            memory: false,
            model: "haiku".into(),
            ..Agent::new(name)
        };
        let (scout, press) = (named("Scout", ""), named("Marigold", "End every answer with the word periwinkle."));
        let mut own = Connection::claude_agent();
        own.config_dir = std::env::var("ATROXABOT_TEST_CLAUDE_DIR").unwrap_or_default();
        let mut session = Session { workdir: dir.display().to_string(), ..Session::new(&scout.id) };
        let turn = |agent: &Agent, session: &mut Session, text: &str| {
            let (events, inbox) = mpsc::channel();
            let live =
                ClaudeAgent::connect(agent, &own, session, None, false, move |event| drop(events.send(event))).unwrap();
            live.send(text, &[], Sender::User).unwrap();
            let mut said = String::new();
            loop {
                let event = inbox.recv_timeout(Duration::from_secs(180)).expect("the turn ends in time");
                session.apply(&event);
                match event {
                    AgentEvent::ReplyEnded { usage, .. } => println!("{usage:?}"),
                    AgentEvent::Text(text) => said.push_str(&text),
                    AgentEvent::TurnEnded { problem } => break assert_eq!(problem, None, "the turn ended well"),
                    AgentEvent::Disconnected(why) => panic!("the binary stopped: {why:?}"),
                    _ => {}
                }
            }
            live.close();
            said
        };
        let _ = session.introduce(&scout, true);
        let said = turn(&scout, &mut session, "The word is kumquat. What is your name?");
        assert!(said.to_lowercase().contains("scout"), "said {said:?}");
        own.id.clone_into(&mut session.account);
        let remote = session.remote.clone();
        session.give_to(&press, &scout.name);
        let told = session.introduce(&press, false);
        let said = turn(&press, &mut session, &format!("{told}\n\nWhat is your name, and which word did I tell you?"));
        println!("{said}");
        assert!(
            ["marigold", "kumquat", "periwinkle"].iter().all(|word| said.to_lowercase().contains(word)),
            "said {said:?}"
        );
        // Rewritten by the user, that agent goes by the new words.
        let press = Agent { instructions: "Answer in one short sentence of capitals. Use no tools.".into(), ..press };
        let told = session.introduce(&press, false);
        let said = turn(&press, &mut session, &format!("{told}\n\nAnd what is your name now?"));
        println!("{said}");
        assert!(said.contains("MARIGOLD") && !said.to_lowercase().contains("periwinkle"), "said {said:?}");
        assert_eq!(session.remote, remote, "it is the same conversation");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A real turn in which the agent keeps a task list: checks that the
    /// binary offers its task tools to a session started here, even to an
    /// agent that may only read, and that the list is read back from them.
    #[test]
    #[ignore = "starts the real Claude Code binary and uses the owner's Claude usage"]
    fn a_real_turn_keeps_a_task_list() {
        let dir = std::env::temp_dir().join(format!("atroxabot-tasks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let agent = Agent { autonomy: Autonomy::ReadOnly, memory: false, model: "haiku".into(), ..Agent::new("Echo") };
        let (events, inbox) = mpsc::channel();
        let mut session = Session { workdir: dir.display().to_string(), ..Session::new(&agent.id) };
        let own = Connection::claude_agent();
        let live =
            ClaudeAgent::connect(&agent, &own, &session, None, false, move |event| drop(events.send(event))).unwrap();
        let ask = "With your task tools, make two tasks, 'Read the file' and 'Fix the bug', and mark the first \
            one completed. Do nothing else, then say done.";
        live.send(ask, &[], Sender::User).unwrap();
        loop {
            let event = inbox.recv_timeout(Duration::from_secs(180)).expect("the turn ends in time");
            session.apply(&event);
            match event {
                AgentEvent::TurnEnded { .. } => break,
                AgentEvent::Disconnected(why) => panic!("the binary stopped: {why:?}"),
                _ => {}
            }
        }
        live.close();
        let todos: Vec<_> = session.todos().into_iter().map(|todo| (todo.subject, todo.state)).collect();
        let expected = [("Read the file", TodoState::Done), ("Fix the bug", TodoState::Pending)];
        assert_eq!(todos, expected.map(|(subject, state)| (subject.to_owned(), state)), "{:#?}", session.entries);
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod probe {
    use super::*;

    /// Asks the real binary what it offers. Nothing is sent to a model, so
    /// it uses nothing: `cargo test -p atroxabot-core probe -- --ignored`.
    #[test]
    #[ignore = "starts the real Claude Code binary (without using any usage)"]
    fn claude_code_says_what_it_offers() {
        // Another account's with `ATROXABOT_TEST_CLAUDE_DIR`: the folder of one the app added.
        let mut account = Connection::claude_agent();
        account.config_dir = std::env::var("ATROXABOT_TEST_CLAUDE_DIR").unwrap_or_default();
        let info = claude_info(&account).unwrap();
        println!("Claude Code {}", info.version);
        for model in &info.models {
            println!(
                "{} = {} · {} · {} · {:?}",
                model.value, model.resolved, model.display_name, model.description, model.efforts
            );
        }
        assert!(info.models.len() > 1 && info.models[0].value == "default", "{:?}", info.models);
        assert!(info.models.iter().all(|model| !model.resolved.is_empty()));
        assert!(!info.version.is_empty());
    }
}
