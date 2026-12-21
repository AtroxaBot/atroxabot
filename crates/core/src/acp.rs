//! The engine of the agents that speak the Agent Client Protocol: the Antigravity CLI (`agy acp`) and Grok
//! Build (`grok agent stdio`) the user installed and signed in to themselves (the `atroxabot-acp` crate).
//!
//! What each agent's maker allows differs, and so does how each is started: that is the business of
//! `antigravity.rs` and `grok.rs`. What is common to both is here: one process serves one session for as long
//! as it is open, the conversation itself is the agent's, resumed by its id, and what the binary says becomes
//! the app's [`AgentEvent`]s ([`Mapper`]). The agent's sign-in never leaves its binary: nothing here reads,
//! copies or sends it, and a session that needs one asks the binary to use the one it has, where its maker
//! has a client do that.
//!
//! The agent asks about a tool call, and the agent's autonomy answers what it settles here ([`Policy`]); the
//! rest is the user's to decide. An agent on auto works in the agent's own auto mode where it has one: its
//! review then lets through what it finds safe, and what it still asks is the user's.
//!
//! What an account offers (its models and their levels) is kept in a file of the app's for each kind of
//! agent, brought up to date by every session that opens: Antigravity takes a minute to start, and Grok says
//! the levels of its models only in a session.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

use atroxabot_acp as sdk;
use serde_json::{Map, Value, json};

use crate::agent::{Agent, Autonomy};
use crate::config::{Config, Connection, ConnectionKind, McpServer, write_private};
use crate::engine::{AgentEvent, Ask, FollowUp, Verdict};
use crate::responses::Usage;
use crate::session::{Session, ToolUse};

/// What is particular to one agent in what the engine says and keeps.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Product {
    /// Which agent it is.
    pub dialect: sdk::Dialect,
    /// The file what its accounts offer is kept in, in the app's folder.
    pub known: &'static str,
    /// What a session says while the agent starts; empty says nothing.
    pub starting: &'static str,
    /// What a session that needs a sign-in is told.
    pub sign_in: &'static str,
    /// What a session says while the agent shows its maker's sign-in in the browser.
    pub signing_in: &'static str,
}

impl Product {
    /// The agent's name, as the user knows it.
    fn name(self) -> &'static str {
        self.dialect.name()
    }
}

/// What the account `connection` of an agent of the protocol offers (Antigravity, Grok Build): what is kept of
/// it, or (`fresh`) what the agent says when asked. Antigravity takes a minute to start, and is asked only when
/// nothing is kept or the user asks anew; Grok answers at once without opening a session, and is always asked.
///
/// # Errors
/// The agent is not installed ([`sdk::Error::NotFound`]), could not be started, or did not answer.
pub fn acp_info(connection: &Connection, fresh: bool) -> Result<sdk::Info, sdk::Error> {
    match connection.kind {
        ConnectionKind::Grok => crate::grok::grok_info(connection),
        _ => crate::antigravity::antigravity_info(connection, fresh),
    }
}

/// The command that signs the user in to the account `connection` of an agent of the protocol: the agent's own
/// (`agy acp --login`, `grok login`), which the app only starts, in a terminal the user sees. `None` when the
/// agent is not installed.
#[must_use]
pub fn acp_login(connection: &Connection) -> Option<crate::claude::TerminalCommand> {
    match connection.kind {
        ConnectionKind::Grok => crate::grok::grok_login(connection),
        _ => crate::antigravity::antigravity_login(connection),
    }
}

/// What is kept of the account `id` in `file`, if anything.
pub(crate) fn known_info(file: &Path, id: &str) -> Option<sdk::Info> {
    let kept: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    info_of(kept.get(id)?)
}

/// Keeps `info` of the account `id` in `file`, or forgets the account with `None`.
pub(crate) fn keep_info(file: &Path, id: &str, info: Option<&sdk::Info>) {
    /// Held while the file is read and written again.
    static WRITING: Mutex<()> = Mutex::new(());
    let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let read = || serde_json::from_slice::<Map<String, Value>>(&std::fs::read(file).ok()?).ok();
    let mut kept = read().unwrap_or_default();
    match info {
        Some(info) => drop(kept.insert(id.to_owned(), info_json(info))),
        None if kept.remove(id).is_none() => return,
        None => {}
    }
    // Losing it costs one slow start, no more.
    let _ = write_private(file, Value::Object(kept).to_string().as_bytes());
}

/// Takes what a session that just opened offers into what is kept of the account `id`: it is the
/// newest word on the models there are, after the binary updated itself say. The model the account
/// picks by itself stays the one last asked for, where it is still there: a session continued says the
/// model it was left with.
pub(crate) fn refresh_known(file: &Path, id: &str, version: &str, offered: &sdk::Catalog) {
    if offered.models.is_empty() || id.is_empty() {
        return;
    }
    let known = known_info(file, id);
    let mut info = known.clone().unwrap_or_else(|| sdk::Info { signed_in: true, ..sdk::Info::default() });
    if !version.is_empty() {
        version.clone_into(&mut info.version);
    }
    let listed = |model: &str| offered.models.iter().any(|listed| listed.id == model);
    // Levels are kept for the models that are still there; the one in use says its own anew.
    info.efforts.retain(|(model, _)| listed(model) && (*model != offered.model || offered.efforts.is_empty()));
    if !offered.efforts.is_empty() {
        info.efforts.push((offered.model.clone(), offered.efforts.clone()));
    }
    let own = info.catalog.model.clone();
    info.catalog = if known.is_some() && listed(&own) {
        sdk::Catalog {
            models: offered.models.clone(),
            efforts: levels_of(&info.efforts, &own),
            model: own,
            effort: info.catalog.effort.clone(),
        }
    } else {
        offered.clone()
    };
    if known.as_ref() != Some(&info) {
        keep_info(file, id, Some(&info));
    }
}

/// The levels of `model` among `efforts`, each a model and its levels; none where it is not among them.
pub(crate) fn levels_of(efforts: &[(String, Vec<sdk::Effort>)], model: &str) -> Vec<sdk::Effort> {
    efforts.iter().find(|(of, _)| of == model).map(|(_, levels)| levels.clone()).unwrap_or_default()
}

/// What an account offers, as it is kept.
fn info_json(info: &sdk::Info) -> Value {
    let levels = |levels: &[sdk::Effort]| -> Vec<Value> {
        levels.iter().map(|level| json!({ "id": level.id, "name": level.name })).collect()
    };
    let models: Vec<Value> = (info.catalog.models.iter())
        .map(|model| json!({ "id": model.id, "name": model.name, "description": model.description }))
        .collect();
    let efforts: Vec<Value> =
        info.efforts.iter().map(|(model, of)| json!({ "model": model, "levels": levels(of) })).collect();
    let commands: Vec<Value> = (info.commands.iter())
        .map(|command| json!({ "name": command.name, "description": command.description, "hint": command.hint }))
        .collect();
    json!({
        "version": info.version,
        "model": info.catalog.model,
        "effort": info.catalog.effort,
        "models": models,
        "efforts": efforts,
        "commands": commands,
    })
}

/// What was kept of an account; `None` for anything but what [`info_json`] writes.
fn info_of(kept: &Value) -> Option<sdk::Info> {
    let text = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
    let list = |value: &Value, key: &str| value.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
    let models: Vec<sdk::Model> = list(kept, "models")
        .iter()
        .map(|model| sdk::Model {
            id: text(model, "id"),
            name: text(model, "name"),
            description: text(model, "description"),
        })
        .filter(|model| !model.id.is_empty())
        .collect();
    if models.is_empty() {
        return None;
    }
    let efforts: Vec<(String, Vec<sdk::Effort>)> = list(kept, "efforts")
        .iter()
        .map(|of| {
            let levels = list(of, "levels");
            let levels = levels.iter().map(|level| sdk::Effort { id: text(level, "id"), name: text(level, "name") });
            (text(of, "model"), levels.filter(|level| !level.id.is_empty()).collect())
        })
        .collect();
    let model = text(kept, "model");
    let in_use = levels_of(&efforts, &model);
    let commands = list(kept, "commands")
        .iter()
        .map(|command| sdk::SlashCommand {
            name: text(command, "name"),
            description: text(command, "description"),
            hint: text(command, "hint"),
        })
        .filter(|command| !command.name.is_empty())
        .collect();
    Some(sdk::Info {
        version: text(kept, "version"),
        signed_in: true,
        catalog: sdk::Catalog { models, model, efforts: in_use, effort: text(kept, "effort") },
        efforts,
        commands,
    })
}

/// What the agent's autonomy settles of what the agent asks, without a card.
#[derive(Debug, Default)]
struct Policy {
    autonomy: Autonomy,
    /// The folder the session works in.
    folder: PathBuf,
    /// Where the agent keeps its notes, which are its own to write too.
    memory: Option<PathBuf>,
    /// The session is in the agent's own auto mode: its review has let through what it found safe.
    reviewed: bool,
}

impl Policy {
    /// The answer to a request about `tool`, where the autonomy gives one; `None` asks the user.
    fn settles(&self, tool: &sdk::Tool) -> Option<sdk::Decision> {
        use sdk::ToolKind as Kind;
        // What a server's tool does is that server's word: only the user, or full autonomy, lets it.
        let looks = matches!(tool.kind, Kind::Read | Kind::Search | Kind::Think) && !tool.mcp;
        let edits = matches!(tool.kind, Kind::Edit | Kind::Delete | Kind::Move) && !tool.mcp;
        match self.autonomy {
            Autonomy::Full => Some(sdk::Decision::AcceptForSession),
            // What the agent's own review still asks about is the user's to decide.
            Autonomy::Auto if self.reviewed => None,
            _ if looks => Some(sdk::Decision::Accept),
            Autonomy::ReadOnly => Some(sdk::Decision::Decline),
            Autonomy::Edits | Autonomy::Auto if edits && self.within(tool) => Some(sdk::Decision::Accept),
            Autonomy::Ask | Autonomy::Edits | Autonomy::Auto => None,
        }
    }

    /// Whether every file `tool` touches is the agent's own: in its folder, or among its notes.
    fn within(&self, tool: &sdk::Tool) -> bool {
        let changed = tool.diffs.iter().map(|diff| diff.path.as_str());
        let mut touched = changed.chain(tool.locations.iter().map(String::as_str)).peekable();
        touched.peek().is_some() && touched.all(|path| self.owns(Path::new(path)))
    }

    fn owns(&self, path: &Path) -> bool {
        // One that climbs out of where it starts is not judged here.
        if path.components().any(|part| matches!(part, Component::ParentDir)) {
            return false;
        }
        // Relative to the folder the binary was started in.
        path.is_relative()
            || under(&self.folder, path)
            || self.memory.as_deref().is_some_and(|notes| under(notes, path))
    }
}

/// Whether `path` lies in the folder `root`, as their names say.
fn under(root: &Path, path: &Path) -> bool {
    let same = |a: &OsStr, b: &OsStr| if cfg!(windows) { a.eq_ignore_ascii_case(b) } else { a == b };
    let mut inner = path.components();
    !root.as_os_str().is_empty()
        && root.components().all(|part| inner.next().is_some_and(|other| same(part.as_os_str(), other.as_os_str())))
}

/// What the engine and the app's side of it both know.
#[derive(Debug, Default)]
struct Shared {
    /// The follow-ups handed to the agent and not taken in yet, by the id they were sent under.
    follow_ups: HashMap<String, FollowUp>,
    /// The questions the agent asked and waits on, by request: the words of each of its questions.
    questions: HashMap<String, Vec<String>>,
    /// A message was sent and its turn has not ended.
    awaiting: bool,
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A running session of an agent that speaks the Agent Client Protocol (Antigravity, Grok Build).
pub struct AcpAgent {
    session: Arc<sdk::Session>,
    shared: Arc<Mutex<Shared>>,
    /// Which agent it is.
    product: Product,
}

impl std::fmt::Debug for AcpAgent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AcpAgent").field("agent", &self.product.name()).finish_non_exhaustive()
    }
}

/// How a session opens.
#[derive(Debug, Default)]
pub(crate) struct Opening {
    /// What the agent was told of its notes ([`Session::account_prompt`]).
    pub memory: Option<String>,
    /// Whether the session's conversation is to be continued.
    pub resume: bool,
    /// Whether the agent's own review lets through what it finds safe from the start: Grok on auto is started
    /// so. Antigravity says it with the mode it is in.
    pub reviewed: bool,
}

/// The name the agent's own review mode goes by, where the agent says its mode (Antigravity).
pub(crate) const AUTO_MODE: &str = "auto";

/// Starts the agent `product` for `agent` on the account `connection`, in the folder of `session`, as
/// `opening` says: `launch` starts its binary with the handler of its events. `emit` is called on a reader
/// thread with everything that happens.
pub(crate) fn start(
    product: Product,
    agent: &Agent,
    connection: &Connection,
    session: &Session,
    opening: Opening,
    launch: impl FnOnce(Box<dyn FnMut(sdk::Event) + Send>) -> Result<sdk::Session, sdk::Error>,
    mut emit: impl FnMut(AgentEvent) + Send + 'static,
) -> Result<AcpAgent, sdk::Error> {
    let Opening { memory, resume, reviewed } = opening;
    // What it is told of the agent's notes stays with the session: a later start says the same.
    if let Some(memory) = memory {
        emit(AgentEvent::Memory(memory));
    }
    // A slow start is said, until the session is open.
    if !product.starting.is_empty() {
        emit(AgentEvent::Status(product.starting.to_owned()));
    }
    let shared: Arc<Mutex<Shared>> = Arc::default();
    let mut policy =
        Policy { autonomy: agent.autonomy, folder: session.folder(), memory: agent.memory_dir(), reviewed };
    let mut mapper = Mapper {
        product,
        asked_resume: resume,
        account: connection.id.clone(),
        shared: Arc::clone(&shared),
        ..Mapper::default()
    };
    // The reader thread answers what the autonomy settles: it is handed the session once there is one.
    let handle: Arc<OnceLock<Weak<sdk::Session>>> = Arc::default();
    let own = Arc::clone(&handle);
    let says_mode = product.dialect == sdk::Dialect::Antigravity;
    let session = launch(Box::new(move |event| {
        if let sdk::Event::Mode(mode) = &event
            && says_mode
        {
            policy.reviewed = mode == AUTO_MODE;
        }
        if let sdk::Event::Approval(request) = &event
            && let Some(decision) = policy.settles(&request.tool)
            && let Some(session) = own.get().and_then(Weak::upgrade)
            && session.respond(&request.request_id, decision).is_ok()
        {
            return;
        }
        for event in mapper.map(event) {
            emit(event);
        }
    }))?;
    let session = Arc::new(session);
    let _ = handle.set(Arc::downgrade(&session));
    Ok(AcpAgent { session, shared, product })
}

impl AcpAgent {
    /// Sends the user's message with the `files` that go with it (pictures
    /// for the model to look at, the rest named by path); the reply arrives
    /// as events.
    ///
    /// # Errors
    /// The process has ended.
    pub fn send(&self, text: &str, files: &[String]) -> Result<(), sdk::Error> {
        lock(&self.shared).awaiting = true;
        self.session.send(&input(text, files), None)
    }

    /// Sends a message the user wrote while the turn runs: the agent puts
    /// it into the turn (reported as an [`AgentEvent::FollowUp`]). One it
    /// does not take in before the turn ends is not reported, and the app
    /// sends it again.
    ///
    /// # Errors
    /// The process has ended.
    pub fn follow_up(&self, message: FollowUp) -> Result<(), sdk::Error> {
        let (id, input) = (message.id.clone(), input(&message.told(), &message.files));
        lock(&self.shared).follow_ups.insert(id.clone(), message);
        self.session.steer(&input, &id)
    }

    /// Has it answer with `model` at `effort` from its next turn on (empty
    /// for the agent's own choice): it sets both as a turn starts, so
    /// nothing is started again.
    pub fn retune(&self, model: &str, effort: &str) {
        let some = |text: &str| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
        self.session.retune(some(model), some(effort));
    }

    /// Stops the turn in progress; the session stays usable.
    pub fn interrupt(&self) {
        // Fails only if the process is gone, which ends the turn anyway.
        let _ = self.session.interrupt();
    }

    /// Answers the approval or the question `id`.
    pub fn decide(&self, id: &str, verdict: Verdict) {
        let asked = lock(&self.shared).questions.remove(id);
        // Fails if the request was withdrawn or the process is gone.
        let _ = match (asked, verdict) {
            (Some(questions), Verdict::Answer(given)) => {
                let given = serde_json::from_str::<Value>(&given).unwrap_or(Value::Null);
                let said = |question: &String| {
                    let answer = given.get("answers").and_then(|answers| answers.get(question));
                    answer.and_then(Value::as_str).unwrap_or_default().to_owned()
                };
                let answers: Vec<String> = questions.iter().map(said).collect();
                let taken = self.session.answer(id, Some(&answers));
                let words = answers.first().filter(|words| !words.trim().is_empty());
                match (taken, words) {
                    // Words of the user's own are none of its choices: it is told so, and reads them next.
                    (Err(sdk::Error::UnknownRequest(_)), Some(words)) => {
                        let said = [sdk::Input::Text(words.clone())];
                        self.session
                            .answer(id, None)
                            .and_then(|()| self.session.steer(&said, &crate::session::new_id()))
                    }
                    (taken, _) => taken,
                }
            }
            // Dismissed: no answer, and the agent carries on without.
            (Some(_), _) => self.session.answer(id, None),
            (None, Verdict::Allow | Verdict::Answer(_)) => self.session.respond(id, sdk::Decision::Accept),
            (None, Verdict::AllowAlways) => self.session.respond(id, sdk::Decision::AcceptForSession),
            (None, Verdict::Deny(_) | Verdict::Refuse(_)) => self.session.respond(id, sdk::Decision::Decline),
        };
    }

    /// Ends the process. Also happens when the value is dropped.
    pub fn close(&self) {
        self.session.close();
    }
}

/// A message as the agent takes it: the words (with the paths of files
/// that are not pictures), then the pictures.
fn input(text: &str, files: &[String]) -> Vec<sdk::Input> {
    crate::codex::message(text, files, sdk::Input::Text, sdk::Input::LocalImage)
}

/// Most that is told of a conversation the agent no longer has to the one started in its place, in bytes.
const CATCH_UP: usize = 24_000;

/// How an agent of the protocol is started for `agent` on `connection` in `session`, with `prompt` for the
/// agent's own instructions ([`Session::account_prompt`]) and the app's own MCP servers `mcp`. What only one
/// maker's agent takes is added to it.
pub(crate) fn options(
    agent: &Agent,
    connection: &Connection,
    session: &Session,
    mcp: &[McpServer],
    prompt: String,
) -> sdk::Options {
    let some = |text: &str| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
    let folder = session.folder();
    // Another account keeps its own conversations: only the one that has this one can resume it.
    let resume = some(&session.remote).filter(|_| session.account == connection.id);
    sdk::Options {
        cwd: Some(folder).filter(|folder| !folder.as_os_str().is_empty()),
        model: some(&agent.model),
        effort: some(&agent.effort),
        // On top of the maker's own: who it is and how it works here.
        instructions: Some(prompt),
        // Should it no longer have the conversation, the one started in its place is told what was said.
        catch_up: resume.as_ref().and_then(|_| some(&session.digest_before_last(CATCH_UP))),
        resume,
        mcp_servers: mcp_servers(mcp),
        ..sdk::Options::default()
    }
}

/// The app's MCP servers as the agent takes them, for this run only.
fn mcp_servers(servers: &[McpServer]) -> Vec<sdk::McpServer> {
    let server = |server: &McpServer| {
        let name = server.name.trim();
        let transport = if server.url.trim().is_empty() {
            let (command, args) = atroxabot_mcp::split_command(&server.command)?;
            sdk::McpTransport::Stdio { command, args, env: server.pairs() }
        } else {
            sdk::McpTransport::Http { url: server.url.trim().to_owned(), headers: server.pairs() }
        };
        (!name.is_empty()).then(|| sdk::McpServer { name: name.to_owned(), transport })
    };
    servers.iter().filter(|server| server.enabled).filter_map(server).collect()
}

/// A tool call of the agent's as the app shows one: the name the app knows the like of by, and its input.
fn call_of(tool: &sdk::Tool) -> (String, Value) {
    use sdk::ToolKind as Kind;
    let given = |key: &str| tool.input.get(key).and_then(Value::as_str).map(str::to_owned);
    let file = || {
        let changed = tool.diffs.first().map(|diff| diff.path.clone());
        changed.or_else(|| tool.locations.first().cloned()).unwrap_or_default()
    };
    // What it is given says most; where it gives nothing, what it calls itself does.
    let or_given = |shaped: Value| if tool.input.is_object() { tool.input.clone() } else { shaped };
    // Its own name where it says one: `Running html_render` is what the binary makes of it.
    let named = || if tool.name.is_empty() { tool.title.clone() } else { tool.name.clone() };
    if tool.mcp {
        let name = match &tool.server {
            Some(server) if !tool.name.is_empty() => format!("mcp__{server}__{}", tool.name),
            _ => named(),
        };
        return (name, tool.input.clone());
    }
    match tool.kind {
        Kind::Execute => {
            let command = tool.command.clone().or_else(|| given("command")).unwrap_or_else(|| tool.title.clone());
            ("Bash".to_owned(), json!({ "command": command, "cwd": tool.cwd }))
        }
        Kind::Edit | Kind::Delete | Kind::Move if !tool.diffs.is_empty() => changes(&tool.diffs),
        Kind::Edit => ("Edit".to_owned(), json!({ "file_path": file() })),
        Kind::Delete => ("Delete".to_owned(), json!({ "file_path": file() })),
        Kind::Move => ("Move".to_owned(), json!({ "file_path": file() })),
        Kind::Read => ("Read".to_owned(), json!({ "file_path": file() })),
        Kind::Search => ("Search".to_owned(), or_given(json!({ "pattern": tool.title }))),
        Kind::WebSearch => {
            let query = given("query").or_else(|| given("Query")).unwrap_or_else(|| tool.title.clone());
            ("WebSearch".to_owned(), json!({ "query": query }))
        }
        Kind::Fetch => ("WebFetch".to_owned(), or_given(json!({ "url": tool.title }))),
        Kind::Think => ("Think".to_owned(), json!({ "text": tool.title })),
        Kind::Subagent => {
            let (kind, role, prompt) = launched(&tool.input);
            let description = if role.is_empty() { named() } else { role };
            let mut input = json!({ "description": description, "prompt": prompt });
            if !kind.is_empty() {
                input["subagent_type"] = kind.into();
            }
            ("Agent".to_owned(), input)
        }
        Kind::Other => (named(), tool.input.clone()),
    }
}

/// The agents a call starts, from what it is given: their kind, what each is there for and what each is
/// asked. Antigravity starts one with a call (`Role`, `Prompt`), or, in its earlier releases, several
/// (`Subagents`).
fn launched(input: &Value) -> (String, String, String) {
    let text = |of: &Value, keys: &[&str]| {
        let found = keys.iter().find_map(|key| of.get(key)?.as_str().map(str::trim).filter(|said| !said.is_empty()));
        found.unwrap_or_default().to_owned()
    };
    let several = input.get("Subagents").and_then(Value::as_array).filter(|several| !several.is_empty());
    let each: Vec<&Value> = several.map_or_else(|| vec![input], |several| several.iter().collect());
    let said = |keys: &[&str], between: &str| {
        let all: Vec<String> = each.iter().map(|one| text(one, keys)).filter(|said| !said.is_empty()).collect();
        all.join(between)
    };
    let kind = if each.len() == 1 { text(each[0], &["TypeName"]) } else { String::new() };
    (kind, said(&["Role"], ", "), said(&["Prompt", "prompt", "task"], "\n\n"))
}

/// The changes to files as the conversation reads them: one file's as what is replaced by what, a new
/// file's as what is written, several files' each under its name.
fn changes(diffs: &[sdk::Diff]) -> (String, Value) {
    let first = diffs.first().map(|diff| diff.path.clone()).unwrap_or_default();
    if diffs.iter().any(|diff| diff.path != first) {
        let file = |diff: &sdk::Diff| {
            let lines = |text: &str, sign: char| {
                text.lines().fold(String::new(), |mut said, line| {
                    said.push(sign);
                    said.push_str(line);
                    said.push('\n');
                    said
                })
            };
            match &diff.old_text {
                None => json!({ "path": diff.path, "kind": "add", "diff": diff.new_text }),
                Some(old) => {
                    let diff_text = format!("@@\n{}{}", lines(old, '-'), lines(&diff.new_text, '+'));
                    json!({ "path": diff.path, "kind": "update", "diff": diff_text })
                }
            }
        };
        let files: Vec<Value> = diffs.iter().map(file).collect();
        return ("Edit".to_owned(), json!({ "file_path": first, "changes": files }));
    }
    if let [sdk::Diff { old_text: None, new_text, .. }] = diffs {
        return ("Write".to_owned(), json!({ "file_path": first, "content": new_text }));
    }
    let edits: Vec<Value> = diffs
        .iter()
        .map(|diff| json!({ "old_string": diff.old_text.clone().unwrap_or_default(), "new_string": diff.new_text }))
        .collect();
    ("Edit".to_owned(), json!({ "file_path": first, "edits": edits }))
}

/// Turns the agent's events into the app's, keeping what a turn needs
/// remembered between them.
#[derive(Debug, Default)]
struct Mapper {
    /// Which agent it is.
    product: Product,
    /// Whether a reply is being written.
    replying: bool,
    /// The session asked to continue a conversation the agent has.
    asked_resume: bool,
    /// The session is open.
    ready: bool,
    /// The account it runs on, whose kept answers a sign-out makes stale.
    account: String,
    /// The model that answers.
    model: String,
    /// The tokens the model's context holds and how many it takes, as last said.
    context: (u64, u64),
    /// The message the text last written belongs to, while text is the latest thing written.
    text_of: Option<String>,
    /// The calls reported so far, and those of them answered.
    calls: HashSet<String>,
    answered: HashSet<String>,
    /// The commands that run, by their call: what each was started as.
    running: HashMap<String, String>,
    /// Those of them a turn ended over: they go on in the background, and the agent says when one ends.
    lingering: HashSet<String>,
    /// How many plans the turn made so far.
    plans: u64,
    /// The binary said it is not signed in.
    signed_out: bool,
    shared: Arc<Mutex<Shared>>,
}

impl Mapper {
    /// Starts the turn's reply if nothing did yet. The whole turn is one
    /// reply: the agent keeps the conversation, so nothing is replayed from it.
    fn begin(&mut self, out: &mut Vec<AgentEvent>) {
        if !self.replying {
            self.replying = true;
            out.push(AgentEvent::ReplyStarted);
        }
    }

    /// What is known of a tool call. It is reported once it runs (an edit
    /// once it says what it changes), is asked about (`asked`), or is done;
    /// and answered when it is done.
    fn tool(&mut self, tool: &sdk::Tool, asked: bool, out: &mut Vec<AgentEvent>) {
        use sdk::ToolKind as Kind;
        let done = tool.status.is_final();
        let edit = matches!(tool.kind, Kind::Edit | Kind::Delete | Kind::Move) && !tool.mcp;
        let runs = tool.status != sdk::ToolStatus::Pending && (!edit || !tool.diffs.is_empty());
        if !self.calls.contains(&tool.id) {
            if !(runs || asked || done) {
                return;
            }
            // No reply is begun for it: what is heard of a call between turns (a command left running
            // ends) is no turn, and nothing would end one.
            self.text_of = None;
            self.calls.insert(tool.id.clone());
            let (name, input) = call_of(tool);
            if tool.kind == Kind::Execute && !tool.mcp && !done {
                self.running.insert(tool.id.clone(), crate::tools::summary(&input));
            }
            out.push(AgentEvent::ToolCall(ToolUse {
                id: tool.id.clone(),
                name,
                input: input.to_string(),
                ..ToolUse::default()
            }));
        }
        // One started to stay is not waited for.
        if tool.daemon {
            self.running.remove(&tool.id);
        }
        if done && self.answered.insert(tool.id.clone()) {
            let failed = tool.status == sdk::ToolStatus::Failed || tool.exit_code.is_some_and(|code| code != 0);
            let output = tool.output.clone().unwrap_or_default();
            out.push(AgentEvent::ToolResult { id: tool.id.clone(), output, is_error: failed });
            self.running.remove(&tool.id);
            if self.lingering.remove(&tool.id) {
                out.push(AgentEvent::Background { id: tool.id.clone(), what: String::new(), ended: true });
            }
        }
    }

    /// Ends the turn: its reply, what it used, and why it failed if it did. The commands it leaves
    /// running go on in the background where they `linger`; a turn that was stopped, or whose process
    /// is gone, leaves none.
    fn end(
        &mut self,
        problem: Option<String>,
        usage: Option<sdk::TokenUsage>,
        linger: bool,
        out: &mut Vec<AgentEvent>,
    ) {
        self.begin(out);
        if linger {
            for (id, what) in &self.running {
                if self.lingering.insert(id.clone()) {
                    out.push(AgentEvent::Background { id: id.clone(), what: what.clone(), ended: false });
                }
            }
        } else {
            self.running.clear();
            let over = self.lingering.drain();
            out.extend(over.map(|id| AgentEvent::Background { id, what: String::new(), ended: true }));
        }
        let spent = usage.unwrap_or_default();
        // What the agent counted for the turn's prompts is what the turn used.
        let turn = Usage {
            input_tokens: spent.input,
            output_tokens: spent.output,
            cached_tokens: spent.cached_input,
            cache_write_tokens: spent.cache_write_input,
        };
        let (held, size) = self.context;
        // What the context holds is what the next request reads: the turn's own count where it says none.
        let usage = Usage { input_tokens: if held > 0 { held } else { spent.input }, ..turn };
        crate::codex::turn_ended(&self.model, turn, usage, size, problem, out);
        // What was handed over and not taken in goes again from the app.
        let mut shared = lock(&self.shared);
        shared.follow_ups.clear();
        shared.awaiting = false;
        drop(shared);
        self.replying = false;
        self.text_of = None;
        // A command that goes on is still known: its end answers the call it was.
        self.calls.retain(|id| self.running.contains_key(id));
        self.answered.clear();
    }

    fn map(&mut self, event: sdk::Event) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        match event {
            sdk::Event::Ready { session_id, resumed, version, catalog } => {
                self.ready = true;
                // What it offers now is what the app's menus show from here on.
                if let Ok(dir) = Config::dir() {
                    refresh_known(&dir.join(self.product.known), &self.account, &version, &catalog);
                }
                self.model = catalog.model;
                out.push(AgentEvent::Remote(session_id));
                out.push(AgentEvent::Status(String::new()));
                if self.asked_resume && !resumed {
                    let name = self.product.name();
                    let note = format!("{name} no longer has the earlier conversation: it starts over from here.");
                    out.push(AgentEvent::Note(note));
                }
            }
            sdk::Event::Catalog(catalog) => self.model = catalog.model,
            sdk::Event::Commands(commands) => {
                let line = |text: &str| text.lines().next().unwrap_or_default().chars().take(160).collect::<String>();
                let commands = commands.into_iter().map(|command| (command.name, line(&command.description)));
                out.push(AgentEvent::Commands(commands.collect()));
            }
            sdk::Event::TurnStarted => {
                out.push(AgentEvent::Working);
                self.begin(&mut out);
            }
            // A message handed over during the turn is taken in: the model reads it here.
            sdk::Event::UserMessage { client_id: Some(id) } => {
                let taken = lock(&self.shared).follow_ups.remove(&id);
                if let Some(message) = taken {
                    self.text_of = None;
                    out.push(message.taken());
                }
            }
            sdk::Event::TextDelta { message_id, text } => {
                self.begin(&mut out);
                // A new message starts a new paragraph.
                let of = message_id.unwrap_or_default();
                if self.text_of.as_deref().is_some_and(|last| last != of) {
                    out.push(AgentEvent::Text("\n\n".to_owned()));
                }
                self.text_of = Some(of);
                out.push(AgentEvent::Text(text));
            }
            sdk::Event::ReasoningDelta { text } => {
                self.begin(&mut out);
                self.text_of = None;
                out.push(AgentEvent::Thinking(text));
            }
            sdk::Event::Tool(tool) => self.tool(&tool, false, &mut out),
            // The agent's plan is its task list: the app reads it from a call of that name.
            sdk::Event::Plan { steps } => {
                let todos: Vec<Value> = steps
                    .iter()
                    .map(|step| {
                        let status = match step.status {
                            sdk::PlanStatus::Pending => "pending",
                            sdk::PlanStatus::InProgress => "in_progress",
                            sdk::PlanStatus::Completed => "completed",
                        };
                        json!({ "content": step.step, "status": status, "activeForm": step.step })
                    })
                    .collect();
                self.text_of = None;
                self.plans += 1;
                let id = format!("plan-{}-{}", crate::session::new_id(), self.plans);
                let input = json!({ "todos": todos }).to_string();
                out.push(AgentEvent::ToolCall(ToolUse {
                    id: id.clone(),
                    name: "TodoWrite".to_owned(),
                    input,
                    ..ToolUse::default()
                }));
                out.push(AgentEvent::ToolResult { id, output: "The plan was updated.".to_owned(), is_error: false });
            }
            sdk::Event::Context { used, size } => {
                self.context = (used, size);
                // The agent counts a turn only when it ends, and says how full the context is after
                // each reply of the model: that much the turn has used at the least, and it shows meanwhile.
                if self.replying && used > 0 {
                    out.push(AgentEvent::Spending { context: Usage::new(used, 0), turn: Vec::new() });
                }
            }
            sdk::Event::Approval(request) => {
                self.tool(&request.tool, true, &mut out);
                let (tool, input) = call_of(&request.tool);
                out.push(AgentEvent::Permission(Ask {
                    id: request.request_id,
                    summary: crate::tools::summary(&input),
                    tool,
                    input: input.to_string(),
                    reason: request.warning.unwrap_or_default(),
                    call: request.tool.id,
                    always: request.can_remember,
                    ..Ask::default()
                }));
            }
            // A question, in the shape the app's question card reads.
            sdk::Event::Question(request) => {
                let question = |asked: &sdk::Question| {
                    let options: Vec<Value> =
                        (asked.options.iter()).map(|(_, text)| json!({ "label": text, "description": "" })).collect();
                    json!({ "question": asked.question, "header": "", "options": options, "multiSelect": asked.multi })
                };
                let questions: Vec<Value> = request.questions.iter().map(question).collect();
                let words: Vec<String> = request.questions.iter().map(|asked| asked.question.clone()).collect();
                let summary = words.first().cloned().unwrap_or_default();
                lock(&self.shared).questions.insert(request.request_id.clone(), words);
                self.begin(&mut out);
                out.push(AgentEvent::Permission(Ask {
                    id: request.request_id,
                    tool: "AskUserQuestion".to_owned(),
                    input: json!({ "questions": questions }).to_string(),
                    summary,
                    ..Ask::default()
                }));
            }
            sdk::Event::RequestResolved { request_id } => {
                lock(&self.shared).questions.remove(&request_id);
                out.push(AgentEvent::PermissionGone(request_id));
            }
            // It has no sign-in to use and shows its maker's own: the wait is said.
            sdk::Event::SigningIn => out.push(AgentEvent::Status(self.product.signing_in.to_owned())),
            sdk::Event::SignInRequired => {
                self.signed_out = true;
                // What was kept of the account says it is signed in: it is asked anew the next time.
                if let Ok(dir) = Config::dir()
                    && !self.account.is_empty()
                {
                    keep_info(&dir.join(self.product.known), &self.account, None);
                }
            }
            // That a conversation could not be continued is said when the session opens, in the app's words.
            sdk::Event::Warning(text) if !self.ready && self.asked_resume && text.contains("continue") => {}
            sdk::Event::Warning(text) => out.push(AgentEvent::Note(sentence(&text))),
            sdk::Event::TurnCompleted { status, stop_reason, error, usage } => {
                let problem = match status {
                    // Being stopped is what was asked for.
                    sdk::TurnStatus::Completed | sdk::TurnStatus::Interrupted => None,
                    sdk::TurnStatus::Failed => {
                        // How the agent says an account ran out (Antigravity's refusal, Grok's rate limit): the app
                        // waits for it or goes on elsewhere, as the agent's maker allows.
                        if matches!(stop_reason.as_str(), "refusal" | "rate_limit") {
                            out.push(AgentEvent::LimitReached);
                        }
                        let said = error.filter(|said| !said.trim().is_empty());
                        Some(said.map_or_else(
                            || "The turn failed.".to_owned(),
                            |said| {
                                if said.contains("not signed in") {
                                    self.product.sign_in.to_owned()
                                } else {
                                    sentence(&said)
                                }
                            },
                        ))
                    }
                };
                // Stopping a turn stops what it ran; one that ended by itself may leave a command running.
                self.end(problem, usage, status != sdk::TurnStatus::Interrupted, &mut out);
            }
            sdk::Event::Closed { exit_code, error } => {
                let why = if self.signed_out {
                    Some(self.product.sign_in.to_owned())
                } else {
                    error.or_else(|| exit_code.filter(|code| *code != 0).map(|code| format!("exit code {code}")))
                };
                // A message it never answered still gets an end, and a reason.
                if self.replying || lock(&self.shared).awaiting {
                    let problem = match &why {
                        Some(why) if self.signed_out => why.clone(),
                        Some(why) => format!("{} stopped unexpectedly: {why}.", self.product.name()),
                        None => format!("{} stopped unexpectedly.", self.product.name()),
                    };
                    self.end(Some(problem), None, false, &mut out);
                }
                // What it left running is the app's to say of now: its process is gone.
                self.running.clear();
                self.lingering.clear();
                out.push(AgentEvent::Disconnected(why));
            }
            // Its own prompt coming back, and the mode it works in (which the answers above go by).
            sdk::Event::UserMessage { .. } | sdk::Event::Mode(_) => {}
        }
        out
    }
}

/// `text` as a sentence of the app's: it begins with a capital and ends with a full stop.
pub(crate) fn sentence(text: &str) -> String {
    let text = text.trim();
    let mut letters = text.chars();
    let Some(first) = letters.next() else { return String::new() };
    let mut said: String = first.to_uppercase().chain(letters).collect();
    if !said.ends_with(['.', '!', '?']) {
        said.push('.');
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mapper of an Antigravity session.
    fn mapper() -> Mapper {
        Mapper { product: crate::antigravity::PRODUCT, ..Mapper::default() }
    }

    fn tool(id: &str, kind: sdk::ToolKind, status: sdk::ToolStatus) -> sdk::Tool {
        sdk::Tool { id: id.into(), title: "Running a tool".into(), kind, status, ..sdk::Tool::default() }
    }

    /// A session that opened on a new conversation, answering with `model`.
    fn ready(session_id: &str, model: &str) -> sdk::Event {
        let catalog = sdk::Catalog { model: model.into(), ..sdk::Catalog::default() };
        sdk::Event::Ready { session_id: session_id.into(), resumed: false, version: String::new(), catalog }
    }

    fn completed(status: sdk::TurnStatus, stop_reason: &str, error: Option<&str>) -> sdk::Event {
        sdk::Event::TurnCompleted {
            status,
            stop_reason: stop_reason.into(),
            error: error.map(str::to_owned),
            usage: Some(sdk::TokenUsage { input: 900, cached_input: 700, output: 40, ..sdk::TokenUsage::default() }),
        }
    }

    #[test]
    fn a_turn_is_one_reply_with_its_calls_and_what_it_used() {
        let mut mapper = mapper();
        let opened = mapper.map(ready("s1", "gemini-3-pro"));
        assert_eq!(opened, [AgentEvent::Remote("s1".into()), AgentEvent::Status(String::new())]);
        assert_eq!(mapper.map(sdk::Event::TurnStarted), [AgentEvent::Working, AgentEvent::ReplyStarted]);
        // Its own prompt comes back, and is not a follow-up.
        assert!(mapper.map(sdk::Event::UserMessage { client_id: None }).is_empty());
        let text = |of: &str, text: &str| sdk::Event::TextDelta { message_id: Some(of.into()), text: text.into() };
        assert_eq!(mapper.map(text("m1", "I'll run ")), [AgentEvent::Text("I'll run ".into())]);
        assert_eq!(mapper.map(text("m1", "them.")), [AgentEvent::Text("them.".into())]);

        // A command: nothing while its input still streams, a call once it runs, its answer when it ends.
        let mut run = tool("c1", sdk::ToolKind::Execute, sdk::ToolStatus::Pending);
        assert!(mapper.map(sdk::Event::Tool(run.clone())).is_empty());
        (run.status, run.command) = (sdk::ToolStatus::InProgress, Some("cargo test".into()));
        let started = mapper.map(sdk::Event::Tool(run.clone()));
        let [AgentEvent::ToolCall(call)] = &started[..] else { panic!("a call: {started:?}") };
        assert_eq!((call.id.as_str(), call.name.as_str()), ("c1", "Bash"));
        assert!(call.input.contains("cargo test"));
        assert!(mapper.map(sdk::Event::Tool(run.clone())).is_empty(), "said once");
        (run.status, run.output, run.exit_code) = (sdk::ToolStatus::Completed, Some("ok\n".into()), Some(0));
        assert_eq!(
            mapper.map(sdk::Event::Tool(run.clone())),
            [AgentEvent::ToolResult { id: "c1".into(), output: "ok\n".into(), is_error: false }]
        );
        assert!(mapper.map(sdk::Event::Tool(run)).is_empty(), "answered once");
        // One that is only heard of as it ends is a call and its answer; a command that failed says so.
        let failed = sdk::Tool { exit_code: Some(1), ..tool("c2", sdk::ToolKind::Execute, sdk::ToolStatus::Completed) };
        let failed = mapper.map(sdk::Event::Tool(failed));
        assert!(matches!(&failed[..], [AgentEvent::ToolCall(_), AgentEvent::ToolResult { is_error: true, .. }]));

        // After a call the next message needs no break; another message after text does.
        assert_eq!(mapper.map(text("m2", "All")), [AgentEvent::Text("All".into())]);
        assert_eq!(
            mapper.map(text("m3", "Done.")),
            [AgentEvent::Text("\n\n".into()), AgentEvent::Text("Done.".into())]
        );

        // How full the context is shows while the turn goes on: the least it used.
        let held = AgentEvent::Spending { context: Usage::new(12_000, 0), turn: Vec::new() };
        assert_eq!(mapper.map(sdk::Event::Context { used: 12_000, size: 1_000_000 }), [held]);
        let ended = mapper.map(completed(sdk::TurnStatus::Completed, "end_turn", None));
        // What the turn used is what Antigravity counted for it; how full the context is, is said apart.
        let used = Usage { input_tokens: 900, output_tokens: 40, cached_tokens: 700, cache_write_tokens: 0 };
        let turn = vec![crate::session::Spent { model: "gemini-3-pro".into(), usage: used, cost: 0.0 }];
        assert_eq!(ended[0], AgentEvent::Spent { turn, total: Vec::new() });
        let AgentEvent::ReplyEnded { usage, model, problem, .. } = &ended[1] else { panic!("the reply ends") };
        assert_eq!((usage.input_tokens, usage.cached_tokens, usage.output_tokens), (12_000, 700, 40));
        assert!(model == "gemini-3-pro" && problem.is_empty());
        assert_eq!(ended[2], AgentEvent::Window(1_000_000));
        assert_eq!(ended.last(), Some(&AgentEvent::TurnEnded { problem: None }));
        // The next turn starts a new reply; being stopped is no failure.
        assert_eq!(mapper.map(sdk::Event::TurnStarted)[1], AgentEvent::ReplyStarted);
        let ended = mapper.map(completed(sdk::TurnStatus::Interrupted, "cancelled", None));
        assert_eq!(ended.last(), Some(&AgentEvent::TurnEnded { problem: None }));
    }

    #[test]
    fn edits_plans_approvals_and_questions_are_mapped() {
        let mut mapper = mapper();
        mapper.map(sdk::Event::TurnStarted);
        // An edit waits until it says what it changes, so that the conversation can show it.
        let mut edit = tool("e1", sdk::ToolKind::Edit, sdk::ToolStatus::InProgress);
        assert!(mapper.map(sdk::Event::Tool(edit.clone())).is_empty());
        edit.diffs = vec![sdk::Diff { path: "src/a.rs".into(), old_text: Some("a".into()), new_text: "b".into() }];
        let started = mapper.map(sdk::Event::Tool(edit));
        let [AgentEvent::ToolCall(call)] = &started[..] else { panic!("a call: {started:?}") };
        assert_eq!(call.name, "Edit");
        let input: Value = serde_json::from_str(&call.input).unwrap();
        assert_eq!(crate::tools::summary(&input), "src/a.rs");
        assert_eq!(input["edits"][0], json!({ "old_string": "a", "new_string": "b" }));
        // A new file is written whole; several files go each under its name.
        let new = sdk::Diff { path: "b.md".into(), old_text: None, new_text: "# B\n".into() };
        assert_eq!(
            changes(std::slice::from_ref(&new)),
            ("Write".into(), json!({ "file_path": "b.md", "content": "# B\n" }))
        );
        let other = sdk::Diff { path: "c.md".into(), old_text: Some("x\ny".into()), new_text: "z".into() };
        let (name, both) = changes(&[new, other]);
        assert_eq!(name, "Edit");
        assert_eq!(both["changes"][0], json!({ "path": "b.md", "kind": "add", "diff": "# B\n" }));
        assert_eq!(both["changes"][1], json!({ "path": "c.md", "kind": "update", "diff": "@@\n-x\n-y\n+z\n" }));

        // What is asked about shows as a call at once, and as a card that names it.
        let mut run = tool("c1", sdk::ToolKind::Execute, sdk::ToolStatus::Pending);
        run.command = Some("rm -rf target".into());
        assert!(mapper.map(sdk::Event::Tool(run.clone())).is_empty());
        let request = sdk::ApprovalRequest {
            request_id: "7".into(),
            tool: run,
            can_remember: true,
            warning: Some("It will not ask again".into()),
        };
        let asked = mapper.map(sdk::Event::Approval(request));
        let [AgentEvent::ToolCall(call), AgentEvent::Permission(ask)] = &asked[..] else { panic!("asked: {asked:?}") };
        assert_eq!((call.id.as_str(), ask.call.as_str(), ask.tool.as_str()), ("c1", "c1", "Bash"));
        assert_eq!((ask.id.as_str(), ask.summary.as_str(), ask.always), ("7", "rm -rf target", true));
        assert_eq!(
            mapper.map(sdk::Event::RequestResolved { request_id: "7".into() }),
            [AgentEvent::PermissionGone("7".into())]
        );

        // The plan is the task list the side panel shows.
        let step = |step: &str, status| sdk::PlanStep { step: step.into(), status };
        let plan = sdk::Event::Plan {
            steps: vec![
                step("Read the file", sdk::PlanStatus::Completed),
                step("Fix the bug", sdk::PlanStatus::InProgress),
            ],
        };
        let mut session = Session::default();
        for event in mapper.map(plan) {
            session.apply(&event);
        }
        let todos: Vec<_> = session.todos().into_iter().map(|todo| (todo.subject, todo.state)).collect();
        assert_eq!(
            todos,
            [
                ("Read the file".to_owned(), crate::session::TodoState::Done),
                ("Fix the bug".to_owned(), crate::session::TodoState::Active)
            ]
        );

        let request = sdk::QuestionRequest {
            request_id: "9".into(),
            questions: vec![
                sdk::Question {
                    question: "Which format?".into(),
                    options: vec![("o1".into(), "JSON".into()), ("o2".into(), "YAML".into())],
                    multi: false,
                },
                sdk::Question {
                    question: "Which parts?".into(),
                    options: vec![("a".into(), "All".into())],
                    multi: true,
                },
            ],
        };
        let asked = mapper.map(sdk::Event::Question(request));
        let [AgentEvent::Permission(ask)] = &asked[..] else { panic!("a question") };
        assert_eq!((ask.tool.as_str(), ask.summary.as_str()), ("AskUserQuestion", "Which format?"));
        let input: Value = serde_json::from_str(&ask.input).unwrap();
        assert_eq!(input["questions"][0]["options"][1]["label"], "YAML");
        assert_eq!(input["questions"][1]["multiSelect"], true);
        assert_eq!(lock(&mapper.shared).questions["9"], ["Which format?", "Which parts?"]);
    }

    #[test]
    fn follow_ups_failures_and_the_end_of_the_process() {
        let mut mapper = Mapper { asked_resume: true, ..mapper() };
        // A conversation Antigravity lost is said once, in the app's words.
        assert!(mapper.map(sdk::Event::Warning("the conversation could not be continued (gone)".into())).is_empty());
        assert!(
            matches!(&mapper.map(ready("s2", ""))[..], [AgentEvent::Remote(_), AgentEvent::Status(_), AgentEvent::Note(note)] if note.contains("starts over"))
        );
        assert_eq!(
            mapper.map(sdk::Event::Warning("Antigravity did not take the model x: no".into())),
            [AgentEvent::Note("Antigravity did not take the model x: no.".into())]
        );

        mapper.map(sdk::Event::TurnStarted);
        let follow_up = FollowUp { id: "f1".into(), text: "Also the docs".into(), ..FollowUp::default() };
        lock(&mapper.shared).follow_ups.insert("f1".into(), follow_up);
        let taken = mapper.map(sdk::Event::UserMessage { client_id: Some("f1".into()) });
        assert!(matches!(&taken[..], [AgentEvent::FollowUp { id, text, .. }] if id == "f1" && text == "Also the docs"));

        // Out of quota: the app is told, to wait for it or go on elsewhere.
        lock(&mapper.shared).follow_ups.insert("f2".into(), FollowUp::default());
        let spent = "the account's Antigravity quota for this period is used up";
        let ended = mapper.map(completed(sdk::TurnStatus::Failed, "refusal", Some(spent)));
        assert_eq!(ended[0], AgentEvent::LimitReached);
        let problem = "The account's Antigravity quota for this period is used up.";
        assert_eq!(ended.last(), Some(&AgentEvent::TurnEnded { problem: Some(problem.into()) }));
        assert!(lock(&mapper.shared).follow_ups.is_empty(), "what was not taken in goes again from the app");
        let ended = mapper.map(completed(sdk::TurnStatus::Failed, "", Some("Antigravity is not signed in")));
        assert_eq!(ended.last(), Some(&AgentEvent::TurnEnded { problem: Some(crate::antigravity::SIGN_IN.into()) }));
        let ended = mapper.map(completed(sdk::TurnStatus::Failed, "", None));
        assert_eq!(ended.last(), Some(&AgentEvent::TurnEnded { problem: Some("The turn failed.".into()) }));

        // A message the process never answered still gets an end, and a reason.
        lock(&mapper.shared).awaiting = true;
        let closed = mapper.map(sdk::Event::Closed { exit_code: Some(3), error: None });
        let problem = "Antigravity stopped unexpectedly: exit code 3.";
        assert!(closed.contains(&AgentEvent::TurnEnded { problem: Some(problem.into()) }));
        assert_eq!(closed.last(), Some(&AgentEvent::Disconnected(Some("exit code 3".into()))));
        let closed = mapper.map(sdk::Event::Closed { exit_code: Some(0), error: None });
        assert_eq!(closed, [AgentEvent::Disconnected(None)]);
    }

    #[test]
    fn the_autonomy_settles_what_it_can() {
        let folder = std::env::temp_dir().join("atroxabot-agy-work");
        let inside = folder.join("src").join("a.rs").display().to_string();
        let outside = std::env::temp_dir().join("elsewhere").join("a.rs").display().to_string();
        let policy = |autonomy| Policy { autonomy, folder: folder.clone(), memory: None, reviewed: false };
        let edit = |path: &str| sdk::Tool {
            diffs: vec![sdk::Diff { path: path.into(), old_text: None, new_text: "x".into() }],
            ..tool("e", sdk::ToolKind::Edit, sdk::ToolStatus::Pending)
        };
        let run = tool("c", sdk::ToolKind::Execute, sdk::ToolStatus::Pending);
        let read = tool("r", sdk::ToolKind::Read, sdk::ToolStatus::Pending);
        let (accept, decline) = (Some(sdk::Decision::Accept), Some(sdk::Decision::Decline));

        // Asking first: looking is free, the rest is the user's.
        let ask = policy(Autonomy::Ask);
        assert_eq!((ask.settles(&read), ask.settles(&edit(&inside)), ask.settles(&run)), (accept, None, None));
        // Editing freely: its own folder only, and never a command.
        for level in [Autonomy::Edits, Autonomy::Auto] {
            let edits = policy(level);
            assert_eq!(edits.settles(&edit(&inside)), accept);
            assert_eq!(edits.settles(&edit("src/a.rs")), accept, "relative to its folder");
            assert_eq!(edits.settles(&edit(&outside)), None);
            assert_eq!(edits.settles(&edit("../a.rs")), None);
            assert_eq!(edits.settles(&tool("e", sdk::ToolKind::Edit, sdk::ToolStatus::Pending)), None, "names no file");
            assert_eq!(edits.settles(&run), None);
        }
        // Its notes are its own too.
        let notes = std::env::temp_dir().join("atroxabot-agy-notes");
        let keeps =
            Policy { autonomy: Autonomy::Edits, folder: folder.clone(), memory: Some(notes.clone()), reviewed: false };
        assert_eq!(keeps.settles(&edit(&notes.join("notes.md").display().to_string())), accept);
        // Looking only: whatever else is asked is refused. Full autonomy: nothing is asked twice.
        let looks = policy(Autonomy::ReadOnly);
        assert_eq!(
            (looks.settles(&read), looks.settles(&edit(&inside)), looks.settles(&run)),
            (accept, decline, decline)
        );
        assert_eq!(policy(Autonomy::Full).settles(&run), Some(sdk::Decision::AcceptForSession));
        // A server's tool is never taken at its word.
        let served = sdk::Tool { mcp: true, ..read.clone() };
        assert_eq!((ask.settles(&served), looks.settles(&served)), (None, decline));
        // Going online is asked about, short of full autonomy.
        let web = tool("w", sdk::ToolKind::WebSearch, sdk::ToolStatus::Pending);
        assert_eq!(
            (ask.settles(&web), policy(Autonomy::Edits).settles(&web), looks.settles(&web)),
            (None, None, decline)
        );
        // In Antigravity's own auto mode its review has spoken: what it still asks is the user's, a read too.
        let reviewed = Policy { reviewed: true, ..policy(Autonomy::Auto) };
        assert_eq!(
            (reviewed.settles(&read), reviewed.settles(&edit(&inside)), reviewed.settles(&run)),
            (None, None, None)
        );
        // The mode is another level's business only as far as that level goes.
        let edits = Policy { reviewed: true, ..policy(Autonomy::Edits) };
        assert_eq!(edits.settles(&read), accept);
    }

    #[test]
    fn calls_are_named_as_the_app_knows_their_like() {
        // A server's tool by its server and its own name; one that says no server by its name alone.
        let served = sdk::Tool {
            mcp: true,
            server: Some("chrome-devtools".into()),
            name: "list_pages".into(),
            input: json!({ "page": 2 }),
            ..tool("m", sdk::ToolKind::Execute, sdk::ToolStatus::InProgress)
        };
        assert_eq!(call_of(&served), ("mcp__chrome-devtools__list_pages".into(), json!({ "page": 2 })));
        let unsorted = sdk::Tool { mcp: true, name: "mcp_files_list".into(), ..served.clone() };
        assert_eq!(call_of(&sdk::Tool { server: None, ..unsorted }).0, "mcp_files_list");
        // A tool of Antigravity's own that the app has no word for keeps its name, not the binary's sentence.
        let own = sdk::Tool {
            title: "Running html_render".into(),
            name: "html_render".into(),
            ..tool("o", sdk::ToolKind::Other, sdk::ToolStatus::InProgress)
        };
        assert_eq!(call_of(&own).0, "html_render");
        assert_eq!(call_of(&tool("o", sdk::ToolKind::Other, sdk::ToolStatus::InProgress)).0, "Running a tool");
        // A search of the web says what it looks for.
        let web = sdk::Tool {
            input: json!({ "query": "rust 2024" }),
            ..tool("w", sdk::ToolKind::WebSearch, sdk::ToolStatus::InProgress)
        };
        assert_eq!(call_of(&web), ("WebSearch".into(), json!({ "query": "rust 2024" })));
        // Another agent: what it is there for and what it is asked, one or several.
        let one = sdk::Tool {
            name: "invoke_subagent".into(),
            input: json!({ "TypeName": "research", "Role": "Codebase Researcher", "Prompt": "Find the parser." }),
            ..tool("a", sdk::ToolKind::Subagent, sdk::ToolStatus::InProgress)
        };
        let expected =
            json!({ "description": "Codebase Researcher", "prompt": "Find the parser.", "subagent_type": "research" });
        assert_eq!(call_of(&one), ("Agent".into(), expected));
        let several =
            json!({ "Subagents": [{ "Role": "Reader", "Prompt": "Read." }, { "Role": "Writer", "Prompt": "Write." }] });
        let (_, input) = call_of(&sdk::Tool { input: several, ..one.clone() });
        assert_eq!(input, json!({ "description": "Reader, Writer", "prompt": "Read.\n\nWrite." }));
        let (_, input) = call_of(&sdk::Tool { input: Value::Null, ..one });
        assert_eq!(input["description"], "invoke_subagent");
    }

    #[test]
    fn a_command_left_running_goes_on_in_the_background() {
        let mut mapper = mapper();
        mapper.map(sdk::Event::TurnStarted);
        let mut build = sdk::Tool {
            command: Some("cargo build".into()),
            ..tool("c1", sdk::ToolKind::Execute, sdk::ToolStatus::InProgress)
        };
        let serve = sdk::Tool {
            command: Some("serve".into()),
            daemon: true,
            ..tool("c2", sdk::ToolKind::Execute, sdk::ToolStatus::InProgress)
        };
        mapper.map(sdk::Event::Tool(build.clone()));
        mapper.map(sdk::Event::Tool(serve));
        // The turn ends over the build: it is said to go on. What was started to stay is not waited for.
        let ended = mapper.map(completed(sdk::TurnStatus::Completed, "end_turn", None));
        let going = AgentEvent::Background { id: "c1".into(), what: "cargo build".into(), ended: false };
        assert!(
            ended.contains(&going)
                && !ended.iter().any(|e| matches!(e, AgentEvent::Background { id, .. } if id == "c2"))
        );
        assert_eq!(ended.last(), Some(&AgentEvent::TurnEnded { problem: None }));
        // Its end answers the call it was, with no turn begun for it: nothing would end one.
        (build.status, build.output, build.exit_code) = (sdk::ToolStatus::Completed, Some("done".into()), Some(0));
        assert_eq!(
            mapper.map(sdk::Event::Tool(build.clone())),
            [
                AgentEvent::ToolResult { id: "c1".into(), output: "done".into(), is_error: false },
                AgentEvent::Background { id: "c1".into(), what: String::new(), ended: true }
            ]
        );
        assert!(mapper.map(sdk::Event::Tool(build)).is_empty());
        // The agent then goes on by itself, which is a turn like any other.
        assert_eq!(mapper.map(sdk::Event::TurnStarted), [AgentEvent::Working, AgentEvent::ReplyStarted]);
        let ended = mapper.map(completed(sdk::TurnStatus::Completed, "", None));
        assert!(!ended.iter().any(|e| matches!(e, AgentEvent::Background { .. })));

        // A turn that is stopped takes what it ran with it, also what an earlier turn left running.
        mapper.map(sdk::Event::TurnStarted);
        let test = sdk::Tool {
            command: Some("cargo test".into()),
            ..tool("c3", sdk::ToolKind::Execute, sdk::ToolStatus::InProgress)
        };
        mapper.map(sdk::Event::Tool(test.clone()));
        assert!(
            mapper.map(completed(sdk::TurnStatus::Completed, "end_turn", None)).contains(&AgentEvent::Background {
                id: "c3".into(),
                what: "cargo test".into(),
                ended: false
            })
        );
        mapper.map(sdk::Event::TurnStarted);
        let stopped = mapper.map(completed(sdk::TurnStatus::Interrupted, "cancelled", None));
        assert!(stopped.contains(&AgentEvent::Background { id: "c3".into(), what: String::new(), ended: true }));
        assert!(mapper.running.is_empty() && mapper.lingering.is_empty());
    }

    #[test]
    fn a_session_that_opens_says_what_the_account_offers_now() {
        let dir = std::env::temp_dir().join(format!("atroxabot-agy-fresh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join(crate::antigravity::PRODUCT.known);
        let level = |id: &str| sdk::Effort { id: id.into(), name: id.into() };
        let model = |id: &str| sdk::Model { id: id.into(), name: id.to_uppercase(), description: String::new() };
        let kept = sdk::Info {
            version: "1.5.4".into(),
            signed_in: true,
            catalog: sdk::Catalog {
                models: vec![model("pro"), model("old")],
                model: "pro".into(),
                efforts: vec![level("low"), level("high")],
                effort: "high".into(),
            },
            efforts: vec![("pro".into(), vec![level("low"), level("high")]), ("old".into(), vec![level("low")])],
            commands: Vec::new(),
        };
        keep_info(&file, "a", Some(&kept));
        // After an update: a model went, one came, and the session (a continued one) is on the new one.
        let now = sdk::Catalog {
            models: vec![model("pro"), model("ultra")],
            model: "ultra".into(),
            efforts: vec![level("medium")],
            effort: "medium".into(),
        };
        refresh_known(&file, "a", "1.5.12", &now);
        let known = known_info(&file, "a").unwrap();
        assert_eq!(known.version, "1.5.12");
        let ids: Vec<&str> = known.catalog.models.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(ids, ["pro", "ultra"]);
        assert_eq!(
            (known.catalog.model.as_str(), known.catalog.effort.as_str()),
            ("pro", "high"),
            "its own pick stays"
        );
        let levels = |of: &str| known.efforts.iter().find(|(model, _)| model == of).map(|(_, levels)| levels.len());
        assert_eq!((levels("pro"), levels("ultra"), levels("old")), (Some(2), Some(1), None));
        // An account never asked is known from its first session; one that lists nothing changes nothing.
        refresh_known(&file, "b", "1.5.12", &now);
        assert_eq!(known_info(&file, "b").map(|info| info.catalog.model), Some("ultra".to_owned()));
        refresh_known(&file, "a", "1.6.0", &sdk::Catalog::default());
        assert_eq!(known_info(&file, "a"), Some(known));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_an_account_offers_is_kept_and_forgotten() {
        let dir = std::env::temp_dir().join(format!("atroxabot-agy-known-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join(crate::antigravity::PRODUCT.known);
        let level = |id: &str| sdk::Effort { id: id.into(), name: id.to_uppercase() };
        let info = sdk::Info {
            version: "1.5.12".into(),
            signed_in: true,
            catalog: sdk::Catalog {
                models: vec![
                    sdk::Model { id: "pro".into(), name: "Pro".into(), description: "The large one".into() },
                    sdk::Model { id: "flash".into(), name: "Flash".into(), description: String::new() },
                ],
                model: "pro".into(),
                efforts: vec![level("low"), level("high")],
                effort: "high".into(),
            },
            efforts: vec![("pro".into(), vec![level("low"), level("high")]), ("flash".into(), vec![level("low")])],
            commands: vec![sdk::SlashCommand {
                name: "compact".into(),
                description: "Summarise".into(),
                hint: String::new(),
            }],
        };
        assert_eq!(known_info(&file, "a"), None);
        keep_info(&file, "a", Some(&info));
        keep_info(&file, "b", Some(&info));
        assert_eq!(known_info(&file, "a"), Some(info.clone()));
        keep_info(&file, "a", None);
        assert_eq!((known_info(&file, "a"), known_info(&file, "b")), (None, Some(info)));
        // A file that says something else is no answer.
        std::fs::write(&file, r#"{"b": {"models": "many"}, "c": 3}"#).unwrap();
        assert_eq!((known_info(&file, "b"), known_info(&file, "c")), (None, None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn servers_are_given_as_they_are() {
        let server = |name: &str, command: &str, url: &str, enabled| McpServer {
            name: name.into(),
            command: command.into(),
            url: url.into(),
            vars: "TOKEN=abc".into(),
            enabled,
        };
        let given = mcp_servers(&[
            server("files", "npx -y files-server", "", true),
            server("remote", "", "https://mcp.example.com", true),
            server("off", "x", "", false),
            server("", "x", "", true),
        ]);
        let pairs = vec![("TOKEN".to_owned(), "abc".to_owned())];
        let stdio = sdk::McpTransport::Stdio {
            command: "npx".into(),
            args: vec!["-y".into(), "files-server".into()],
            env: pairs.clone(),
        };
        let http = sdk::McpTransport::Http { url: "https://mcp.example.com".into(), headers: pairs };
        assert_eq!(
            given,
            [
                sdk::McpServer { name: "files".into(), transport: stdio },
                sdk::McpServer { name: "remote".into(), transport: http }
            ]
        );
        assert_eq!(sentence("the reply was cut off"), "The reply was cut off.");
    }

    #[test]
    fn a_grok_session_says_its_limit_and_its_name() {
        let mut mapper = Mapper { product: crate::grok::PRODUCT, asked_resume: true, ..Mapper::default() };
        let opened = mapper.map(ready("s", ""));
        assert!(matches!(&opened[..], [_, _, AgentEvent::Note(note)] if note.starts_with("Grok Build no longer has")));
        mapper.map(sdk::Event::TurnStarted);
        let ended = mapper.map(completed(
            sdk::TurnStatus::Failed,
            "rate_limit",
            Some("the account's Grok Build usage limit is reached"),
        ));
        assert_eq!(ended[0], AgentEvent::LimitReached);
        // A refusal is the model's own, not a used-up account: Grok ends such a turn as done.
        mapper.map(sdk::Event::TurnStarted);
        let ended = mapper.map(completed(sdk::TurnStatus::Completed, "refusal", None));
        assert!(!ended.contains(&AgentEvent::LimitReached));
        let ended = mapper.map(completed(sdk::TurnStatus::Failed, "", Some("Grok Build is not signed in")));
        assert_eq!(ended.last(), Some(&AgentEvent::TurnEnded { problem: Some(crate::grok::SIGN_IN.into()) }));
        lock(&mapper.shared).awaiting = true;
        let closed = mapper.map(sdk::Event::Closed { exit_code: Some(2), error: None });
        let problem = "Grok Build stopped unexpectedly: exit code 2.";
        assert!(closed.contains(&AgentEvent::TurnEnded { problem: Some(problem.into()) }));
    }
}
