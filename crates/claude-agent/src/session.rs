//! A running Claude Code process: its pipes, reader threads and the control protocol.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufReader, Read};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use atroxabot_cli::{Line, exit_error, keep_said, lock, read_line, reap, send, stop};
use serde_json::{Map, Value, json};

use crate::cli::build_args;
use crate::host::{HostTools, Said, called, response, success};
use crate::parse::{Parsed, answer, is_refusal, parse_line};
use crate::{ElicitationAnswer, Error, Event, Info, McpServerStatus, Options, PlanUsage, find_cli, initialize_request};

/// Longest line accepted from the binary; a longer one is dropped and reported.
const MAX_LINE: usize = 8 * 1024 * 1024;
/// How long [`Session::close`] waits at each step: the binary needs a moment after end of input to flush its
/// session file.
const GRACE: Duration = Duration::from_secs(5);
/// What explains nothing of an exit among the binary's stderr lines: stack frames (`at …`) and the runtime's
/// own banner (`Bun v1.2 (…)`, `Node.js v22`).
const UNTELLING: [&str; 3] = ["at ", "Bun v", "Node.js v"];

type Callback = Box<dyn FnMut(Event) + Send>;
/// What is done once a control request is answered: with what the answer says, or `Err` and the reason when
/// it was refused.
type Answered = Box<dyn FnOnce(Result<Value, String>) + Send>;

/// The answer to an [`Event::Permission`].
#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    /// The tool may run.
    Allow {
        /// Input to run the tool with; `None` runs it with the input it asked for.
        updated_input: Option<Value>,
        /// Permission updates to apply, e.g. the request's `suggestions` to stop asking for this kind of call.
        updated_permissions: Vec<Value>,
    },
    /// The tool may not run.
    Deny {
        /// Shown to the model as the reason.
        message: String,
        /// Also stop the turn.
        interrupt: bool,
    },
}

/// A connection to a running Claude Code process.
///
/// All methods take `&self` and may be called from any thread; writes are serialized. Dropping the session closes
/// it, which can block for a few seconds (see [`Session::close`]).
pub struct Session {
    shared: Arc<Shared>,
}

/// State shared with the reader threads.
struct Shared {
    /// The binary's standard input; `None` once closed.
    stdin: Mutex<Option<ChildStdin>>,
    child: Mutex<Child>,
    /// Inputs of the permission requests not yet answered, by request id.
    pending: Mutex<HashMap<String, Value>>,
    /// The caller's callback; dropped after [`Event::Closed`].
    callback: Mutex<Option<Callback>>,
    next_request: AtomicU64,
    ask_permissions: bool,
    answer_elicitations: bool,
    /// The elicitations not yet answered, by request id.
    asked: Mutex<HashSet<String>>,
    /// The caller's own tools, if it has any.
    host: Option<HostTools>,
    /// The calls of them not yet answered: MCP's id of each, by request id.
    hosted: Mutex<HashMap<String, Value>>,
    /// The end of what the binary wrote to stderr, to say why it stopped.
    said: Mutex<VecDeque<String>>,
    /// What to do once each of these control requests is answered, by request id.
    waiting: Mutex<HashMap<String, Answered>>,
}

/// The variable the official SDK sets so that the binary reports its session state.
const READS_SESSION_STATE: &str = "CLAUDE_CODE_SDK_READS_SESSION_STATE";

/// What a Claude Code session (or an app made with the Agent SDK) hands the
/// programs it starts: its own marks, the label it reports itself under,
/// and a way back into it. An app started from inside one (as a developer
/// does) would pass them on, and its own sessions would then run as part of
/// that one and report its label (`claude-desktop`, `sdk-ts`, `cli`) as
/// theirs. None goes on: Claude Code labels its process itself.
const HOST_SESSION: [&str; 11] = [
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_AGENT_SDK_VERSION",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_PID",
    "CLAUDE_EFFORT",
];

/// Takes from `command` what the host session would hand on ([`HOST_SESSION`]).
/// Started from inside a Claude Code session (`nested`), the account folder
/// it used goes too: an account of the caller's names its own in its
/// options, and Claude Code's default is the one with none.
fn leave_host_session(command: &mut std::process::Command, nested: bool) {
    for name in HOST_SESSION {
        command.env_remove(name);
    }
    if nested {
        command.env_remove("CLAUDE_CONFIG_DIR");
    }
}

impl Session {
    /// Starts the Claude Code binary and sends the `initialize` control request.
    ///
    /// `on_event` receives everything that arrives, on the thread that reads the output, possibly before this
    /// function returns. The last event is [`Event::Closed`], after which the callback is dropped. It should
    /// return quickly and not panic, since nothing else is read meanwhile; sending from it is fine,
    /// [`Session::close`] would stall it for the grace period.
    ///
    /// # Errors
    /// [`Error::NotFound`] when no binary is found, [`Error::BatchScript`] for a `.cmd`/`.bat` path on Windows,
    /// [`Error::InvalidOption`] for a refused option, [`Error::Spawn`] when the binary cannot be started, and
    /// [`Error::Io`] when the first write or a reader thread fails.
    pub fn connect(options: &Options, on_event: impl FnMut(Event) + Send + 'static) -> Result<Self, Error> {
        let path = find_cli().ok_or(Error::NotFound)?;
        let mut command = atroxabot_cli::command(&path).map_err(Error::from_cli)?;
        command.args(build_args(options)?).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        // The environment is inherited, but for what a Claude Code session the app was started from would hand on.
        leave_host_session(&mut command, std::env::var_os("CLAUDECODE").is_some());
        // As the official SDK does (unless the caller says otherwise): the binary then says when it runs a turn,
        // one it starts by itself included, and when it is idle ([`Event::SessionState`]).
        if !options.env.iter().any(|(key, _)| key.eq_ignore_ascii_case(READS_SESSION_STATE)) {
            command.env(READS_SESSION_STATE, "1");
        }
        command.envs(options.env.iter().map(|(key, value)| (key, value)));
        if let Some(cwd) = &options.cwd {
            if !cwd.is_dir() {
                return Err(Error::InvalidOption(format!("working directory does not exist: {}", cwd.display())));
            }
            command.current_dir(cwd);
        }
        let mut child = atroxabot_cli::spawn(&mut command).map_err(Error::Spawn)?;
        let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let callback: Callback = Box::new(on_event);
        let shared = Arc::new(Shared {
            stdin: Mutex::new(stdin),
            child: Mutex::new(child),
            pending: Mutex::new(HashMap::new()),
            callback: Mutex::new(Some(callback)),
            next_request: AtomicU64::new(1),
            ask_permissions: options.ask_permissions,
            answer_elicitations: options.answer_elicitations,
            asked: Mutex::new(HashSet::new()),
            host: options.host.clone(),
            hosted: Mutex::new(HashMap::new()),
            said: Mutex::new(VecDeque::new()),
            waiting: Mutex::new(HashMap::new()),
        });
        // From here on an early return drops the session, which stops the process.
        let session = Self { shared };

        let (stderr_open, stderr_closed) = mpsc::channel::<()>();
        let shared = Arc::clone(&session.shared);
        let spawned = thread::Builder::new().name("claude-agent-stderr".into()).spawn(move || {
            if let Some(stderr) = stderr {
                shared.read_stderr(stderr);
            }
            drop(stderr_open);
        });
        spawned.map_err(Error::Io)?;
        let shared = Arc::clone(&session.shared);
        let spawned = thread::Builder::new().name("claude-agent-stdout".into()).spawn(move || {
            let pipe_error = stdout.and_then(|stdout| shared.read_stdout(stdout));
            shared.finish(pipe_error, &stderr_closed);
        });
        spawned.map_err(Error::Io)?;

        session.request(&initialize_request(options))?;
        Ok(session)
    }

    /// Sends a user message, starting a turn (or queueing behind the running one).
    ///
    /// # Errors
    /// [`Error::Closed`] after the session closed, [`Error::Io`] when the write fails.
    pub fn send(&self, text: &str) -> Result<(), Error> {
        self.send_message(&text.into(), None, true)
    }

    /// Sends a user message whose `content` is what the Messages API takes: a string, or a list of blocks
    /// (`{"type":"text",...}`, `{"type":"image","source":{"type":"base64",...}}`), under the id `uuid` when one
    /// is given. A message sent while a turn runs is taken into that turn after its running tool calls (or starts the next turn if
    /// it ends first); with `--replay-user-messages` the binary replays it, under the same id, at that moment.
    /// One a person typed (`typed`) is marked so (`origin`), and only those the binary counts in a result's
    /// [`TurnResult::queued_turn_count`](crate::TurnResult::queued_turn_count); say it of no other.
    ///
    /// # Errors
    /// [`Error::Closed`] after the session closed, [`Error::Io`] when the write fails.
    pub fn send_message(&self, content: &Value, uuid: Option<&str>, typed: bool) -> Result<(), Error> {
        self.shared.write(&user_message(content, uuid, typed))
    }

    /// Answers the [`Event::HostCall`] with this `request_id`: what the tool `said`, or why it `failed`.
    ///
    /// # Errors
    /// [`Error::UnknownRequest`] when no such call is pending (already answered, or withdrawn),
    /// [`Error::Closed`] after the session closed, [`Error::Io`] when the write fails.
    pub fn host_answer(&self, request_id: &str, said: &str, failed: bool) -> Result<(), Error> {
        let Some(id) = lock(&self.shared.hosted).remove(request_id) else {
            return Err(Error::UnknownRequest(request_id.to_owned()));
        };
        self.shared.write(&response(request_id, &called(&id, said, failed)))
    }

    /// Asks the binary to stop the running turn. The turn still ends with an [`Event::Result`]. Messages sent
    /// meanwhile and not taken in yet are dropped when `cancel_queued`, and otherwise answered next, each in a
    /// turn of its own (builds before 2.1.219 always answer them).
    ///
    /// # Errors
    /// [`Error::Closed`] after the session closed, [`Error::Io`] when the write fails.
    pub fn interrupt(&self, cancel_queued: bool) -> Result<(), Error> {
        self.request(&json!({"subtype": "interrupt", "cancel_queued": cancel_queued}))
    }

    /// Stops one task of the session: a subagent, or a command or monitor running in the background, by its
    /// [`Task::task_id`](crate::Task::task_id). Its end arrives as an [`Event::Task`]; a refusal (it already
    /// ended) as an [`Event::Error`].
    ///
    /// # Errors
    /// [`Error::Closed`] after the session closed, [`Error::Io`] when the write fails.
    pub fn stop_task(&self, task_id: &str) -> Result<(), Error> {
        self.request(&json!({"subtype": "stop_task", "task_id": task_id}))
    }

    /// Asks how the session's MCP servers are doing; the answer arrives as an [`Event::McpStatus`]. Servers
    /// (a Claude account's claude.ai connectors among them) connect in the background after the start, so an
    /// early answer may list none or some still `pending`.
    ///
    /// # Errors
    /// [`Error::Closed`] after the session closed, [`Error::Io`] when the write fails.
    pub fn mcp_status(&self) -> Result<(), Error> {
        self.request(&json!({"subtype": "mcp_status"}))
    }

    /// Asks what the context window holds, by kind, as `/context` shows it; the answer arrives as an
    /// [`Event::ContextUsage`]. Claude Code works it out itself: no message is sent, so nothing is used.
    ///
    /// # Errors
    /// [`Error::Closed`] after the session closed, [`Error::Io`] when the write fails.
    pub fn context_usage(&self) -> Result<(), Error> {
        self.request(&json!({"subtype": "get_context_usage", "detail": "summary"}))
    }

    /// Asks where the account's plan limits stand, as Claude Code's `/usage` shows them; the answer arrives as
    /// an [`Event::PlanUsage`]. Claude Code fetches them from Anthropic with its own sign-in (or answers from
    /// what it fetched in the last minute), without the model, so nothing is used. The scan of local
    /// transcripts `/usage` also shows is skipped. Anthropic calls the request experimental: a version that
    /// drops it refuses it, which arrives as an [`Event::Error`].
    ///
    /// # Errors
    /// [`Error::Closed`] after the session closed, [`Error::Io`] when the write fails.
    pub fn plan_usage(&self) -> Result<(), Error> {
        self.request(&json!({"subtype": "get_usage", "skip_behaviors": true}))
    }

    /// Changes settings of the running session, as the official SDK's `applyFlagSettings` does: `settings`
    /// is merged into what `--settings` gave the binary. `{"model": …}` has it answer with another model
    /// from its next turn on (`null` for the account's default) and `{"effortLevel": …}` at another effort
    /// (`null` for the model's usual one), with no restart: the conversation, and whatever runs in the
    /// background, stay.
    ///
    /// `done` is called once, on the reader thread, when the binary has answered: `Ok` when the change is
    /// made, `Err` with its reason when it refused (an [`Event::Error`] says so too) or when the process
    /// ended first. A message sent before that may still be answered under the old settings.
    ///
    /// # Errors
    /// [`Error::Closed`] after the session closed, [`Error::Io`] when the write fails; `done` is then dropped
    /// uncalled.
    pub fn apply_settings(
        &self,
        settings: &Value,
        done: impl FnOnce(Result<(), String>) + Send + 'static,
    ) -> Result<(), Error> {
        let request = json!({"subtype": "apply_flag_settings", "settings": settings});
        self.request_then(&request, move |answer| done(answer.map(drop)))
    }

    /// Takes back the message that was sent under `uuid` ([`Session::send_message`]), as the official SDK's
    /// `cancelAsyncMessage` does. `done` is called once, on the reader thread: with `true` when it still
    /// waited and is never read, with `false` when it was taken in already, the binary refused (one that
    /// does not know the request; an [`Event::Error`] says so too) or the process ended first.
    ///
    /// # Errors
    /// [`Error::Closed`] after the session closed, [`Error::Io`] when the write fails; `done` is then dropped
    /// uncalled.
    pub fn take_back(&self, uuid: &str, done: impl FnOnce(bool) + Send + 'static) -> Result<(), Error> {
        let request = json!({"subtype": "cancel_async_message", "message_uuid": uuid});
        self.request_then(&request, move |answer| done(answer.is_ok_and(|said| said["cancelled"] == true)))
    }

    /// Answers the [`Event::Permission`] with this `request_id`.
    ///
    /// # Errors
    /// [`Error::UnknownRequest`] when no such request is pending (already answered, or withdrawn by an
    /// [`Event::PermissionCancelled`]), [`Error::Closed`] after the session closed, [`Error::Io`] when the write
    /// fails.
    pub fn respond(&self, request_id: &str, decision: Decision) -> Result<(), Error> {
        let Some(input) = lock(&self.shared.pending).remove(request_id) else {
            return Err(Error::UnknownRequest(request_id.to_owned()));
        };
        self.shared.write(&decision_response(request_id, decision, input))
    }

    /// Answers the [`Event::Elicitation`] with this `request_id`.
    ///
    /// # Errors
    /// [`Error::UnknownRequest`] when no such request is pending (already answered, or withdrawn by an
    /// [`Event::PermissionCancelled`]), [`Error::Closed`] after the session closed, [`Error::Io`] when the write
    /// fails.
    pub fn answer(&self, request_id: &str, answer: ElicitationAnswer) -> Result<(), Error> {
        if !lock(&self.shared.asked).remove(request_id) {
            return Err(Error::UnknownRequest(request_id.to_owned()));
        }
        self.shared.write(&elicitation_response(request_id, answer))
    }

    /// Ends the session: closes the binary's input, waits up to five seconds for it to exit by itself, then kills
    /// it. Idempotent, never panics, and returns within about fifteen seconds at worst (normally well under one).
    ///
    /// [`Event::Closed`] is delivered by the reader thread, usually moments after this returns; events already on
    /// their way may still arrive before it.
    pub fn close(&self) {
        stop(&self.shared.stdin, &self.shared.child, GRACE);
    }

    /// Sends a control request and has `done` called with its answer, on the reader thread.
    fn request_then(
        &self,
        request: &Value,
        done: impl FnOnce(Result<Value, String>) + Send + 'static,
    ) -> Result<(), Error> {
        let id = format!("req_{}", self.shared.next_request.fetch_add(1, Ordering::Relaxed));
        lock(&self.shared.waiting).insert(id.clone(), Box::new(done));
        let sent = self.shared.write(&json!({"type": "control_request", "request_id": id, "request": request}));
        if sent.is_err() {
            lock(&self.shared.waiting).remove(&id);
        }
        sent
    }

    /// Sends a control request. Its outcome arrives on the reader thread: success is dropped, failure becomes
    /// an [`Event::Error`].
    fn request(&self, request: &Value) -> Result<(), Error> {
        let id = self.shared.next_request.fetch_add(1, Ordering::Relaxed);
        self.shared.write(&json!({"type": "control_request", "request_id": format!("req_{id}"), "request": request}))
    }
}

/// Asks the binary what it offers (its models and the account it is signed in to) without sending it a
/// message, so nothing is used: starts it, waits up to `timeout` for its answer to `initialize`, and stops it.
///
/// # Errors
/// The binary could not be started, ended first, or did not answer in time.
pub fn info(options: &Options, timeout: Duration) -> Result<Info, Error> {
    let (answers, inbox) = mpsc::channel();
    let session = Session::connect(options, move |event| {
        let answer = match event {
            Event::Ready(info) => Ok(info),
            Event::Closed { error, .. } => Err(error.unwrap_or_else(|| "it stopped before answering".to_owned())),
            _ => return,
        };
        // The receiver is gone once an answer was taken.
        let _ = answers.send(answer);
    })?;
    let answer = inbox.recv_timeout(timeout);
    session.close();
    match answer {
        Ok(Ok(info)) => Ok(info),
        Ok(Err(why)) => Err(Error::NoInfo(why)),
        Err(_) => Err(Error::NoInfo("it did not answer in time".to_owned())),
    }
}

/// Asks the binary which MCP servers a session of it gets (a Claude account's claude.ai connectors among them)
/// and how each is doing, without sending it a message, so nothing is used. Asks every second until the list
/// stops changing and nothing is `pending`, or until `timeout`, then stops it.
///
/// # Errors
/// The binary could not be started, ended first, or never answered.
pub fn mcp_servers(options: &Options, timeout: Duration) -> Result<Vec<McpServerStatus>, Error> {
    /// How long one answer may take.
    const ANSWER: Duration = Duration::from_secs(3);
    let (answers, inbox) = mpsc::channel();
    let session = Session::connect(options, move |event| {
        let answer = match event {
            Event::Ready(_) => Ok(None),
            Event::McpStatus(servers) => Ok(Some(servers)),
            Event::Closed { error, .. } => Err(error.unwrap_or_else(|| "it stopped before answering".to_owned())),
            _ => return,
        };
        let _ = answers.send(answer);
    })?;
    let deadline = Instant::now() + timeout;
    let mut latest: Option<Vec<McpServerStatus>> = None;
    let outcome = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match inbox.recv_timeout(left.min(ANSWER)) {
            Ok(Ok(Some(servers))) => {
                let settled = !servers.is_empty()
                    && servers.iter().all(|server| server.status != "pending")
                    && latest.as_ref() == Some(&servers);
                latest = Some(servers);
                if settled {
                    break Ok(());
                }
                thread::sleep(Duration::from_secs(1).min(deadline.saturating_duration_since(Instant::now())));
            }
            Ok(Err(why)) => break Err(why),
            Err(_) if left.is_zero() => break Ok(()),
            // Ready (ask now), or no answer yet (ask again).
            Ok(Ok(None)) | Err(_) => {}
        }
        if Instant::now() >= deadline {
            break Ok(());
        }
        if let Err(e) = session.mcp_status() {
            break Err(e.to_string());
        }
    };
    session.close();
    match (outcome, latest) {
        (Ok(()), Some(servers)) => Ok(servers),
        (Ok(()), None) => Err(Error::NoInfo("it did not answer in time".to_owned())),
        (Err(why), _) => Err(Error::NoInfo(why)),
    }
}

/// Asks the binary where the account's plan limits stand (see [`Session::plan_usage`]) without sending it a
/// message, so nothing is used: starts it, asks once it is ready, waits up to `timeout` for the answer, and
/// stops it.
///
/// # Errors
/// [`Error::Unsupported`] when the binary refuses the request or answers it in a shape this crate does not
/// know (a version that dropped or changed it); otherwise the binary could not be started, ended first, or did
/// not answer in time.
pub fn plan_usage(options: &Options, timeout: Duration) -> Result<PlanUsage, Error> {
    /// What the reader thread heard.
    enum Heard {
        Ready,
        Usage(PlanUsage),
        Refused(String),
        Unknown,
        Closed(String),
    }
    let (answers, inbox) = mpsc::channel();
    let session = Session::connect(options, move |event| {
        let heard = match event {
            Event::Ready(_) => Heard::Ready,
            Event::PlanUsage(usage) => Heard::Usage(usage),
            Event::Error(why) if is_refusal(&why) => Heard::Refused(why),
            Event::Other { kind, .. } if kind == "control_response" => Heard::Unknown,
            Event::Closed { error, .. } => {
                Heard::Closed(error.unwrap_or_else(|| "it stopped before answering".to_owned()))
            }
            _ => return,
        };
        // The receiver is gone once an answer was taken.
        let _ = answers.send(heard);
    })?;
    let deadline = Instant::now() + timeout;
    let mut asked = false;
    let outcome = loop {
        match inbox.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Heard::Ready) if !asked => {
                asked = true;
                if let Err(e) = session.plan_usage() {
                    break Err(e);
                }
            }
            Ok(Heard::Usage(usage)) => break Ok(usage),
            Ok(Heard::Refused(why)) if asked => break Err(Error::Unsupported(why)),
            Ok(Heard::Unknown) if asked => {
                break Err(Error::Unsupported("its answer has a shape not known here".into()));
            }
            // Before it was asked, only `initialize` can have failed.
            Ok(Heard::Refused(why) | Heard::Closed(why)) => break Err(Error::NoInfo(why)),
            Ok(Heard::Ready | Heard::Unknown) => {}
            Err(_) => break Err(Error::NoInfo("it did not answer in time".to_owned())),
        }
    };
    session.close();
    outcome
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}

impl Shared {
    /// Writes one message as a line to the binary's input.
    fn write(&self, message: &Value) -> Result<(), Error> {
        send(&self.stdin, message).map_err(Error::from_cli)
    }

    fn emit(&self, event: Event) {
        if let Some(callback) = lock(&self.callback).as_mut() {
            callback(event);
        }
    }

    /// Tells the binary a control request of its own failed, so it does not wait for an answer.
    fn refuse(&self, request_id: &str, why: &str) {
        let response = json!({"subtype": "error", "request_id": request_id, "error": why});
        // A failed write means the process is going away; `Closed` will say so.
        let _ = self.write(&json!({"type": "control_response", "response": response}));
    }

    fn handle(&self, parsed: Parsed) {
        match parsed {
            Parsed::Nothing => {}
            Parsed::Unsupported { request_id, subtype } => {
                self.refuse(&request_id, &format!("Unsupported control request subtype: {subtype}"));
            }
            Parsed::Host { request_id, server, message } => {
                let host = self.host.as_ref().filter(|host| host.server == server);
                match host.map(|host| host.hear(&request_id, &message)) {
                    None => self.refuse(&request_id, &format!("there is no server {server} here")),
                    // A failed write means the process is going away; `Closed` will say so.
                    Some(Said::Reply(reply)) => drop(self.write(&response(&request_id, &reply))),
                    Some(Said::Call(call, id)) => {
                        lock(&self.hosted).insert(request_id, id);
                        self.emit(Event::HostCall(call));
                    }
                }
            }
            Parsed::Event(Event::Permission(request)) if !self.ask_permissions => {
                self.refuse(&request.request_id, "canUseTool callback is not provided");
            }
            Parsed::Event(Event::Permission(request)) => {
                lock(&self.pending).insert(request.request_id.clone(), request.input.clone());
                self.emit(Event::Permission(request));
            }
            Parsed::Event(Event::Elicitation(request)) if !self.answer_elicitations => {
                // A failed write means the process is going away; `Closed` will say so.
                let _ = self.write(&elicitation_response(&request.request_id, ElicitationAnswer::Decline));
            }
            Parsed::Event(Event::Elicitation(request)) => {
                lock(&self.asked).insert(request.request_id.clone());
                self.emit(Event::Elicitation(request));
            }
            Parsed::Event(Event::PermissionCancelled { request_id }) => {
                // A call of the caller's tool that was given up on is not to be answered any more.
                lock(&self.hosted).remove(&request_id);
                // The binary also cancels requests we refused; only report the ones the caller has seen.
                let seen = lock(&self.pending).remove(&request_id).is_some();
                if seen || lock(&self.asked).remove(&request_id) {
                    self.emit(Event::PermissionCancelled { request_id });
                }
            }
            Parsed::Event(event) => self.emit(event),
        }
    }

    /// Does what waits for the control request `line` answers, if it is such an answer and something waits.
    fn answered(&self, line: &str) {
        if lock(&self.waiting).is_empty() {
            return;
        }
        let Some((id, said)) = answer(line) else { return };
        // Not while the lock is held: what is done may send the next request.
        let done = lock(&self.waiting).remove(&id);
        if let Some(done) = done {
            done(said);
        }
    }

    /// Reads the binary's output until it ends. Returns the read error, if that is what ended it.
    fn read_stdout(&self, stdout: impl Read) -> Option<String> {
        let mut reader = BufReader::new(stdout);
        loop {
            match read_line(&mut reader, MAX_LINE) {
                Ok(Line::Text(line)) => {
                    self.answered(&line);
                    self.handle(parse_line(&line));
                }
                Ok(Line::TooLong) => self.emit(Event::Error(format!("dropped a line longer than {MAX_LINE} bytes"))),
                Ok(Line::End) => return None,
                Err(error) => return Some(error.to_string()),
            }
        }
    }

    fn read_stderr(&self, stderr: impl Read) {
        let mut reader = BufReader::new(stderr);
        loop {
            match read_line(&mut reader, MAX_LINE) {
                Ok(Line::Text(line)) => {
                    let line = line.trim_end();
                    if !line.is_empty() {
                        keep_said(&mut lock(&self.said), line);
                    }
                }
                Ok(Line::TooLong) => {}
                Ok(Line::End) | Err(_) => return,
            }
        }
    }

    /// Runs on the output thread once the output ended: reaps the process and reports [`Event::Closed`].
    fn finish(&self, pipe_error: Option<String>, stderr_closed: &mpsc::Receiver<()>) {
        let exit_code = reap(&self.child, pipe_error.is_some());
        // Let the last error lines through first; bounded, because a grandchild may keep that pipe open.
        let _ = stderr_closed.recv_timeout(Duration::from_secs(1));
        let error = exit_error("the Claude Code binary", pipe_error, exit_code, &self.said, &UNTELLING);
        *lock(&self.stdin) = None;
        lock(&self.pending).clear();
        lock(&self.asked).clear();
        lock(&self.hosted).clear();
        // What still waited for an answer will get none.
        let waiting: Vec<Answered> = lock(&self.waiting).drain().map(|(_, done)| done).collect();
        for done in waiting {
            done(Err("the Claude Code binary stopped before it answered".into()));
        }
        let callback = lock(&self.callback).take();
        if let Some(mut callback) = callback {
            callback(Event::Closed { exit_code, error });
        }
    }
}

/// The `control_response` that answers a `can_use_tool` request.
fn decision_response(request_id: &str, decision: Decision, original_input: Value) -> Value {
    let mut response = Map::new();
    match decision {
        Decision::Allow { updated_input, updated_permissions } => {
            response.insert("behavior".into(), "allow".into());
            response.insert("updatedInput".into(), updated_input.unwrap_or(original_input));
            if !updated_permissions.is_empty() {
                response.insert("updatedPermissions".into(), updated_permissions.into());
            }
        }
        Decision::Deny { message, interrupt } => {
            response.insert("behavior".into(), "deny".into());
            response.insert("message".into(), message.into());
            if interrupt {
                response.insert("interrupt".into(), true.into());
            }
        }
    }
    success(request_id, &Value::Object(response))
}

/// The line that gives the binary a user message.
fn user_message(content: &Value, uuid: Option<&str>, typed: bool) -> Value {
    let mut message = json!({
        "type": "user",
        "message": {"role": "user", "content": content},
        "parent_tool_use_id": null,
        "session_id": "default",
    });
    if typed {
        message["origin"] = json!({"kind": "human"});
    }
    if let Some(uuid) = uuid {
        message["uuid"] = uuid.into();
    }
    message
}

/// The `control_response` that answers an `elicitation` request.
fn elicitation_response(request_id: &str, answer: ElicitationAnswer) -> Value {
    let response = match answer {
        ElicitationAnswer::Accept(content) if content.is_object() => json!({"action": "accept", "content": content}),
        ElicitationAnswer::Accept(_) => json!({"action": "accept"}),
        ElicitationAnswer::Decline => json!({"action": "decline"}),
        ElicitationAnswer::Cancel => json!({"action": "cancel"}),
    };
    success(request_id, &response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Block, SystemPrompt};

    #[test]
    fn nothing_of_a_host_session_is_handed_on() {
        let removed = |nested: bool| {
            let mut command = std::process::Command::new("claude");
            command.env("CLAUDE_CODE_ENTRYPOINT", "claude-desktop");
            leave_host_session(&mut command, nested);
            // An account of the caller's names its folder after this.
            command.env("CLAUDE_CONFIG_DIR", "/accounts/a");
            let mut gone: Vec<String> = command
                .get_envs()
                .filter(|(_, value)| value.is_none())
                .map(|(name, _)| name.to_string_lossy().into_owned())
                .collect();
            gone.sort();
            (gone, command.get_envs().any(|(name, value)| name == "CLAUDE_CONFIG_DIR" && value.is_some()))
        };
        let (gone, folder) = removed(false);
        assert_eq!(gone.len(), HOST_SESSION.len());
        assert!(gone.iter().any(|name| name == "CLAUDE_CODE_ENTRYPOINT"), "the label is Claude Code's own");
        assert!(folder);
        let (gone, folder) = removed(true);
        assert!(!gone.iter().any(|name| name == "CLAUDE_CONFIG_DIR"), "the account's own folder is set after");
        assert!(folder);
        // Claude Code's default account, started from inside a session: not that session's folder.
        let mut command = std::process::Command::new("claude");
        leave_host_session(&mut command, true);
        assert!(command.get_envs().any(|(name, value)| name == "CLAUDE_CONFIG_DIR" && value.is_none()));
    }

    #[test]
    fn allow_echoes_the_original_input() {
        let decision = Decision::Allow { updated_input: None, updated_permissions: Vec::new() };
        let expected = json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": "cli_1",
                "response": {"behavior": "allow", "updatedInput": {"command": "ls"}},
            },
        });
        assert_eq!(decision_response("cli_1", decision, json!({"command": "ls"})), expected);
    }

    #[test]
    fn allow_with_changes() {
        let rule = json!({"type": "addRules", "behavior": "allow", "destination": "session"});
        let decision = Decision::Allow {
            updated_input: Some(json!({"command": "ls -a"})),
            updated_permissions: vec![rule.clone()],
        };
        let response = decision_response("cli_2", decision, json!({"command": "ls"}));
        let expected = json!({"behavior": "allow", "updatedInput": {"command": "ls -a"}, "updatedPermissions": [rule]});
        assert_eq!(response["response"]["response"], expected);
    }

    #[test]
    fn elicitations_are_answered_as_the_sdk_answers_them() {
        let answered = |answer| elicitation_response("cli_4", answer)["response"].clone();
        let accepted = answered(ElicitationAnswer::Accept(json!({"region": "eu"})));
        assert_eq!(
            accepted,
            json!({"subtype": "success", "request_id": "cli_4",
            "response": {"action": "accept", "content": {"region": "eu"}}})
        );
        let opened = answered(ElicitationAnswer::Accept(Value::Null));
        assert_eq!(opened["response"], json!({"action": "accept"}), "a page has no content");
        assert_eq!(answered(ElicitationAnswer::Decline)["response"], json!({"action": "decline"}));
        assert_eq!(answered(ElicitationAnswer::Cancel)["response"], json!({"action": "cancel"}));
    }

    #[test]
    fn initialize_says_only_what_the_caller_does() {
        assert_eq!(initialize_request(&Options::default()), json!({"subtype": "initialize", "hooks": null}));
        let options = Options { forward_subagent_text: true, stop_tasks: true, ..Options::default() };
        let request = initialize_request(&options);
        assert_eq!(
            (request["forwardSubagentText"].clone(), request["perTaskStopAffordance"].clone()),
            (json!(true), json!(true))
        );
    }

    #[test]
    fn deny_with_and_without_interrupt() {
        let deny = |interrupt| {
            let decision = Decision::Deny { message: "not now".into(), interrupt };
            decision_response("cli_3", decision, Value::Null)["response"]["response"].clone()
        };
        assert_eq!(deny(false), json!({"behavior": "deny", "message": "not now"}));
        assert_eq!(deny(true), json!({"behavior": "deny", "message": "not now", "interrupt": true}));
    }

    /// Uses no model and none of the owner's usage, but Claude Code asks Anthropic: run by hand after Claude
    /// Code changes, to confirm that `get_usage` (which Anthropic calls experimental) is still answered in the
    /// shape this crate reads. Prints no email address.
    #[test]
    #[ignore = "talks to the real Claude Code binary"]
    fn live_plan_usage() {
        let options = Options { cwd: Some(std::env::temp_dir()), ..Options::default() };
        let path = find_cli().expect("no Claude Code binary installed");
        println!("cli: {}", path.display());
        let usage = plan_usage(&options, Duration::from_secs(60)).expect("get_usage was not answered");
        println!("subscription {:?}, plan limits apply: {}", usage.subscription, usage.available);
        let limits = usage.limits.expect("no limits: an API key, or Anthropic's usage page did not answer");
        for window in limits.windows.iter().chain(limits.models.iter().flatten()) {
            println!("{}: {:.0}% until {}", window.name, window.utilization * 100.0, window.resets_at);
        }
        let names: Vec<&str> = limits.windows.iter().map(|window| window.name.as_str()).collect();
        assert!(names.contains(&"five_hour") && names.contains(&"seven_day"), "plan windows: {names:?}");
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        assert!(limits.windows.iter().all(|window| window.resets_at > now), "every window says when it resets");
        assert!(limits.models.is_some(), "a fresh answer says which models have a week of their own");
    }

    /// Uses the owner's Claude usage (two short replies): run by hand when Claude Code changes, to confirm
    /// that a running session takes another model and effort, and says so, and refuses what it does not know.
    #[test]
    #[ignore = "talks to the real Claude Code binary"]
    fn live_settings_change() {
        let (sender, events) = mpsc::channel();
        let options = Options {
            cwd: Some(std::env::temp_dir()),
            system_prompt: SystemPrompt::Custom("Reply with exactly: pong".into()),
            model: Some("haiku".into()),
            effort: Some("low".into()),
            ..Options::default()
        };
        let session = Session::connect(&options, move |event| drop(sender.send(event))).unwrap();
        let answered_by = |session: &Session| {
            session.send("ping").unwrap();
            let mut model = String::new();
            loop {
                match events.recv_timeout(Duration::from_secs(180)).expect("the turn takes too long") {
                    Event::Assistant { model: seen, .. } => model = seen,
                    Event::Result(result) => {
                        assert!(!result.is_error, "{result:?}");
                        return model;
                    }
                    Event::Closed { exit_code, error } => panic!("closed early: {exit_code:?} {error:?}"),
                    Event::Error(error) => println!("error: {error}"),
                    _ => {}
                }
            }
        };
        let first = answered_by(&session);
        println!("first reply by {first}");
        assert!(first.contains("haiku"), "{first}");

        let change = |settings: Value| {
            let (done, outcome) = mpsc::channel();
            session.apply_settings(&settings, move |result| drop(done.send(result))).unwrap();
            outcome.recv_timeout(Duration::from_secs(60)).expect("the change was not answered")
        };
        let changed = change(json!({"model": "sonnet", "effortLevel": "medium"}));
        println!("model and effort: {changed:?}");
        assert_eq!(changed, Ok(()));
        let second = answered_by(&session);
        println!("second reply by {second}");
        assert!(second.contains("sonnet"), "{second}");
        // Effort alone, back to the model's usual one, and one it does not know.
        println!("effort alone: {:?}", change(json!({"effortLevel": "high"})));
        println!("usual effort: {:?}", change(json!({"effortLevel": null})));
        // What it does not know, it may take all the same: the turn that follows then says so.
        println!("unknown effort: {:?}", change(json!({"effortLevel": "no-such-effort"})));
        println!("unknown model: {:?}", change(json!({"model": "no-such-model-1"})));
        println!("mistyped: {:?}", change(json!({"effortLevel": 7})));
    }

    /// Uses the owner's Claude usage (one short turn): run by hand when Claude Code changes, to confirm that a
    /// message sent while a command runs can be taken back until it was read, and is then never read.
    #[test]
    #[ignore = "talks to the real Claude Code binary"]
    fn live_take_back() {
        let (sender, events) = mpsc::channel();
        let options = Options {
            cwd: Some(std::env::temp_dir()),
            system_prompt: SystemPrompt::Custom("Do what the user asks, then answer in one short line.".into()),
            model: Some("haiku".into()),
            effort: Some("low".into()),
            allowed_tools: vec!["Bash(sleep 6)".into()],
            env: std::env::var("ATROXABOT_TEST_CLAUDE_DIR")
                .map(|dir| vec![("CLAUDE_CONFIG_DIR".to_owned(), dir)])
                .unwrap_or_default(),
            ..Options::default()
        };
        let session = Session::connect(&options, move |event| drop(sender.send(event))).unwrap();
        session.send("Run exactly this command with Bash: sleep 6. Then say every fruit I named.").unwrap();
        let (wrong, right) = ("6f0c1f8e-1111-4222-8333-000000000001", "6f0c1f8e-1111-4222-8333-000000000002");
        let take_back = |uuid: &str| {
            let (done, outcome) = mpsc::channel();
            session.take_back(uuid, move |back| _ = done.send(back)).unwrap();
            outcome.recv_timeout(Duration::from_secs(60)).expect("it was not answered")
        };
        let (mut said, mut sent) = (String::new(), false);
        loop {
            match events.recv_timeout(Duration::from_secs(180)).expect("the turn takes too long") {
                Event::Assistant { blocks, .. } => {
                    for block in blocks {
                        match block {
                            Block::ToolUse { .. } if !sent => {
                                sent = true;
                                session.send_message(&json!("I name the mango."), Some(wrong), true).unwrap();
                                session.send_message(&json!("I name the papaya."), Some(right), true).unwrap();
                                std::thread::sleep(Duration::from_secs(1));
                                assert!(take_back(wrong), "it waited");
                                assert!(!take_back(wrong), "it is gone");
                            }
                            Block::Text(text) => said.push_str(&text),
                            _ => {}
                        }
                    }
                }
                Event::Result(result) => {
                    assert!(!result.is_error, "{result:?}");
                    if result.queued_turn_count == 0 {
                        break;
                    }
                }
                Event::Closed { exit_code, error } => panic!("closed early: {exit_code:?} {error:?}"),
                _ => {}
            }
        }
        println!("{said}");
        assert!(sent && !take_back(right), "it was read");
        let said = said.to_lowercase();
        assert!(said.contains("papaya") && !said.contains("mango"), "{said}");
    }

    /// Uses the owner's Claude usage (four short replies): run by hand when Claude Code changes, to confirm
    /// that a conversation is resumed as a copy of its own, cut after a message (`--fork-session` with
    /// `--resume-session-at`), and that the one it was copied from is left as it was.
    #[test]
    #[ignore = "talks to the real Claude Code binary"]
    fn live_fork_at_a_message() {
        let options = Options {
            cwd: Some(std::env::temp_dir()),
            system_prompt: SystemPrompt::Custom(
                "You keep a list of the words the user asks you to keep. Answer in one short line.".into(),
            ),
            model: Some("haiku".into()),
            effort: Some("low".into()),
            // Another account's with `ATROXABOT_TEST_CLAUDE_DIR`: the folder of one the app added.
            env: std::env::var("ATROXABOT_TEST_CLAUDE_DIR")
                .map(|dir| vec![("CLAUDE_CONFIG_DIR".to_owned(), dir)])
                .unwrap_or_default(),
            ..Options::default()
        };
        // One turn: what was said, the id of its last message, and the conversation's id.
        let turn = |session: &Session, events: &mpsc::Receiver<Event>, text: &str| {
            session.send(text).unwrap();
            let (mut said, mut last) = (String::new(), String::new());
            loop {
                match events.recv_timeout(Duration::from_secs(180)).expect("the turn takes too long") {
                    Event::Assistant { blocks, uuid, parent_tool_use_id: None, .. } => {
                        last = uuid;
                        said.extend(blocks.into_iter().filter_map(|block| match block {
                            Block::Text(text) => Some(text),
                            _ => None,
                        }));
                    }
                    Event::Result(result) => {
                        assert!(!result.is_error, "{result:?}");
                        // Whether a copy goes on counting where the conversation it was taken from stood.
                        let counted: u64 = result.model_usage.iter().map(|model| model.output_tokens).sum();
                        println!("counted so far: ${:?}, {counted} tokens written", result.total_cost_usd);
                        return (said, last, result.session_id);
                    }
                    Event::Closed { exit_code, error } => panic!("closed early: {exit_code:?} {error:?}"),
                    Event::Error(error) => println!("error: {error}"),
                    _ => {}
                }
            }
        };
        let (sender, events) = mpsc::channel();
        let session = Session::connect(&options, move |event| drop(sender.send(event))).unwrap();
        let (_, first, id) = turn(&session, &events, "Keep the word: walnut.");
        let (_, second, same) = turn(&session, &events, "Keep the word: harbour.");
        println!("conversation {id}: first turn ended at {first}, second at {second}");
        assert!(!first.is_empty() && first != second && id == same, "every message has an id of its own");
        session.close();

        // A copy cut after the first turn knows the first word and not the second.
        let (sender, events) = mpsc::channel();
        let forked =
            Options { resume: Some(id.clone()), fork_session: true, resume_at: Some(first), ..options.clone() };
        let fork = Session::connect(&forked, move |event| drop(sender.send(event))).unwrap();
        let (said, _, fork_id) = turn(&fork, &events, "Which words do you keep? Name every one.");
        println!("the fork {fork_id} keeps: {said}");
        let said = said.to_lowercase();
        assert!(said.contains("walnut") && !said.contains("harbour"), "{said}");
        assert_ne!(fork_id, id, "a fork is a conversation of its own");
        fork.close();

        // From another folder (a session forked into a worktree of its own): said, not required.
        let elsewhere = std::env::temp_dir().join("atroxabot-fork-elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let (sender, events) = mpsc::channel();
        let moved = Options { cwd: Some(elsewhere), ..forked };
        let far = Session::connect(&moved, move |event| drop(sender.send(event))).unwrap();
        far.send("Which words do you keep? Name every one.").unwrap();
        let mut said = String::new();
        loop {
            match events.recv_timeout(Duration::from_secs(180)) {
                Ok(Event::Assistant { blocks, .. }) => {
                    said.extend(blocks.into_iter().filter_map(|block| match block {
                        Block::Text(text) => Some(text),
                        _ => None,
                    }));
                }
                Ok(Event::Result(result)) => {
                    println!("from another folder: error={} {:?} said {said:?}", result.is_error, result.result);
                    break;
                }
                Ok(Event::Closed { exit_code, error }) => {
                    println!("from another folder: closed {exit_code:?} {error:?}");
                    break;
                }
                Ok(Event::Error(error)) => println!("from another folder: error {error}"),
                Ok(_) => {}
                Err(error) => panic!("the turn takes too long: {error}"),
            }
        }
        far.close();

        // The one it was copied from still holds both, under the id it had.
        let (sender, events) = mpsc::channel();
        let resumed = Options { resume: Some(id.clone()), ..options };
        let original = Session::connect(&resumed, move |event| drop(sender.send(event))).unwrap();
        let (said, _, original_id) = turn(&original, &events, "Which words do you keep? Name every one.");
        println!("the original {original_id} keeps: {said}");
        let said = said.to_lowercase();
        assert!(said.contains("walnut") && said.contains("harbour"), "{said}");
        assert_eq!(original_id, id);
        original.close();
    }

    #[test]
    fn a_message_is_marked_as_typed_only_where_a_person_did() {
        let typed = user_message(&"hi".into(), Some("u"), true);
        assert_eq!((&typed["origin"]["kind"], &typed["uuid"]), (&json!("human"), &json!("u")));
        let other = user_message(&"hi".into(), None, false);
        assert!(other.get("origin").is_none() && other.get("uuid").is_none(), "nothing is claimed of it");
    }

    #[test]
    fn what_waits_for_an_answer_is_done_once_with_how_it_went() {
        let shared = Shared {
            stdin: Mutex::new(None),
            child: Mutex::new(
                std::process::Command::new(std::env::current_exe().unwrap())
                    .arg("--list")
                    .stdout(Stdio::null())
                    .spawn()
                    .unwrap(),
            ),
            pending: Mutex::new(HashMap::new()),
            callback: Mutex::new(None),
            next_request: AtomicU64::new(1),
            ask_permissions: false,
            answer_elicitations: false,
            host: None,
            hosted: Mutex::new(HashMap::new()),
            asked: Mutex::new(HashSet::new()),
            said: Mutex::new(VecDeque::new()),
            waiting: Mutex::new(HashMap::new()),
        };
        let (sender, outcomes) = mpsc::channel();
        for id in ["req_1", "req_2", "req_3"] {
            let (sender, id) = (sender.clone(), id.to_owned());
            let done: Answered = Box::new(move |outcome| drop(sender.send((id, outcome))));
            lock(&shared.waiting).insert(done_key(&shared), done);
        }
        shared.answered(
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_2","response":{}}}"#,
        );
        shared.answered(
            r#"{"type":"control_response","response":{"subtype":"error","request_id":"req_1","error":"no"}}"#,
        );
        // Another line, an answer to a request nothing waits for, and the same answer again change nothing.
        shared.answered(r#"{"type":"system","subtype":"status"}"#);
        shared.answered(
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_9","response":{}}}"#,
        );
        shared.answered(
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_2","response":{}}}"#,
        );
        assert_eq!(outcomes.try_recv(), Ok(("req_2".to_owned(), Ok(json!({})))));
        assert_eq!(outcomes.try_recv(), Ok(("req_1".to_owned(), Err("no".to_owned()))));
        assert!(outcomes.try_recv().is_err());
        // The process ends: what still waits is told so.
        let (open, closed) = mpsc::channel::<()>();
        drop(open);
        shared.finish(None, &closed);
        let (id, outcome) = outcomes.try_recv().expect("the last one is answered too");
        assert!(id == "req_3" && outcome.is_err_and(|why| why.contains("stopped")));
    }

    /// The id the next control request would go under.
    fn done_key(shared: &Shared) -> String {
        format!("req_{}", shared.next_request.fetch_add(1, Ordering::Relaxed))
    }

    /// Uses the owner's Claude usage: run by hand, once, to confirm the wire format against the real binary.
    #[test]
    #[ignore = "talks to the real Claude Code binary"]
    fn live_ping_pong() {
        let (sender, events) = mpsc::channel();
        let options = Options {
            cwd: Some(std::env::temp_dir()),
            system_prompt: SystemPrompt::Custom("Reply with exactly: pong".into()),
            max_turns: Some(1),
            include_partial_messages: true,
            ..Options::default()
        };
        let path = find_cli().expect("no Claude Code binary installed");
        println!("cli: {}", path.display());
        println!("args: {:?}", build_args(&options).unwrap());
        let session = Session::connect(&options, move |event| drop(sender.send(event))).unwrap();
        session.send("ping").unwrap();

        let (mut init, mut streamed, mut complete) = (false, String::new(), String::new());
        let result = loop {
            match events.recv_timeout(Duration::from_secs(180)).expect("the turn takes too long") {
                Event::Init(seen) => {
                    println!("init keys: {:?}", seen.raw.as_object().unwrap().keys().collect::<Vec<_>>());
                    println!(
                        "init: model={} permissionMode={} tools={} mcp={:?}",
                        seen.model,
                        seen.permission_mode,
                        seen.tools.len(),
                        seen.mcp_servers
                    );
                    assert!(!seen.session_id.is_empty() && !seen.model.is_empty() && !seen.cwd.is_empty());
                    init = true;
                }
                Event::TextDelta { text, .. } => streamed.push_str(&text),
                Event::Assistant { blocks, usage, error, .. } => {
                    println!("assistant: {blocks:?} {usage:?} error={error:?}");
                    complete.extend(blocks.into_iter().filter_map(|block| match block {
                        Block::Text(text) => Some(text),
                        _ => None,
                    }));
                }
                Event::Result(result) => break result,
                Event::Closed { exit_code, error } => panic!("closed early: {exit_code:?} {error:?}"),
                Event::Other { kind, subtype, .. } => println!("other: {kind}/{subtype}"),
                other => println!("{other:?}"),
            }
        };
        println!("result: {result:?}");
        assert!(init, "no system/init before the result");
        assert!(streamed.to_lowercase().contains("pong"), "streamed text: {streamed:?}");
        assert!(complete.to_lowercase().contains("pong"), "assistant text: {complete:?}");
        assert!(!result.is_error && result.subtype == "success" && !result.session_id.is_empty());

        session.close();
        assert!(matches!(session.send("again"), Err(Error::Closed)));
        loop {
            match events.recv_timeout(Duration::from_secs(10)).expect("no Closed after close()") {
                Event::Closed { exit_code, error } => {
                    assert_eq!((exit_code, error), (Some(0), None));
                    break;
                }
                other => println!("after close: {other:?}"),
            }
        }
        assert!(events.recv().is_err(), "the callback is dropped after Closed");
    }
}
