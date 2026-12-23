//! A running agent process: its pipes, its reader threads and what the caller asks of it.

use std::collections::VecDeque;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, TryLockError};
use std::thread;
use std::time::{Duration, Instant};

use atroxabot_cli::json::{field, text};
use atroxabot_cli::{
    Line, base64, dismiss, exit_error, keep_said, lock, read_line, reap, send, stop, strip_ansi, write_line,
};
use serde_json::{Value, json};

use crate::machine::{Command, Machine, Message, Output, Part, initialize_params, not_signed_in, request_line};
use crate::parse::{self, AUTH_REQUIRED, Incoming, Refusal, Settings, opt_text};
use crate::process::{reclaim, run_dir, temp_env};
use crate::{Decision, Dialect, Effort, Error, Event, Info, Input, Options, SlashCommand};

/// Longest line accepted from the binary; a longer one is dropped and reported.
const MAX_LINE: usize = 16 * 1024 * 1024;
/// How long [`Session::close`] waits at each step: the binary needs a moment after end of input to save its
/// conversation.
const GRACE: Duration = Duration::from_secs(5);
/// What explains nothing of an exit among the binary's stderr lines: lines of a stack trace.
const UNTELLING: [&str; 3] = ["at ", "File \"", "goroutine "];
/// The largest picture sent along with a message, in bytes; the binary takes no larger.
const MAX_PICTURE: u64 = 10 * 1024 * 1024;
/// The models [`info`] asks for their levels of thinking, at most.
const MAX_MODELS: usize = 64;
/// How long [`command`] waits for the binary to name its slash commands, which it does just after a session opened.
const NAMING: Duration = Duration::from_secs(10);
/// The most of an answer to a [`command`] that is kept, in bytes.
const MAX_SAID: usize = 64 * 1024;

type Callback = Box<dyn FnMut(Event) + Send>;

/// A connection to a running agent process and the one session (conversation) it has open there.
///
/// All methods take `&self` and may be called from any thread, also from the callback; writes are serialized.
/// What is asked before the session is open ([`Event::Ready`]) waits and is sent, in order, once it is.
/// Dropping the session closes it, which can block for a few seconds (see [`Session::close`]).
pub struct Session {
    shared: Arc<Shared>,
}

/// State shared with the reader threads.
struct Shared {
    /// The binary's standard input; `None` once closed.
    stdin: Mutex<Option<ChildStdin>>,
    child: Mutex<Child>,
    /// The protocol's state. Held while its lines are written and its events queued, so that both leave in
    /// the order it made them; never held while the callback runs.
    machine: Mutex<Machine>,
    /// The caller's callback; dropped after [`Event::Closed`].
    callback: Mutex<Option<Callback>>,
    /// What the callback is still to be given. Events come from the reader threads and from the caller's own
    /// (a message sent begins a turn), which may be inside the callback: whoever holds the callback empties
    /// the queue, so no two calls run at once and none waits for itself.
    queue: Mutex<VecDeque<Event>>,
    /// Why the session could not go on, when it is this crate that ended the process.
    failure: Mutex<Option<String>>,
    /// The session was closed or the process ended: nothing is accepted any more.
    closed: AtomicBool,
    /// The end of what the binary wrote to stderr, to say why it stopped.
    said: Mutex<VecDeque<String>>,
    /// The process's own temporary folder, removed once it has ended.
    temp: Mutex<Option<PathBuf>>,
    /// Which agent it is, for what is said of it.
    dialect: Dialect,
}

/// A started agent: the process, the folder its session works in, and its own temporary folder.
type Launched = (Child, String, Option<PathBuf>);

/// Starts the binary for `options`, its input and output piped.
fn launch(options: &Options, stderr: Stdio) -> Result<Launched, Error> {
    if options.program.as_os_str().is_empty() {
        return Err(Error::NotFound);
    }
    let mut command = atroxabot_cli::command(&options.program).map_err(Error::from_cli)?;
    command.args(&options.args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(stderr);
    // The environment is inherited as it is: the binary signs in from what it finds there and in its own
    // folder, which is none of this crate's business.
    command.envs(options.env.iter().map(|(key, value)| (key, value)));
    let cwd = match &options.cwd {
        Some(cwd) if cwd.is_dir() => {
            command.current_dir(cwd);
            cwd.clone()
        }
        Some(cwd) => {
            return Err(Error::InvalidOption(format!("working directory does not exist: {}", cwd.display())));
        }
        None => std::env::current_dir().map_err(Error::Io)?,
    };
    // The protocol wants the folder named in full.
    let cwd = std::path::absolute(&cwd).unwrap_or(cwd);
    // What it unpacks at its start goes where it can be taken away again, whatever becomes of the process.
    let temp = match &options.temp {
        Some(root) => Some(run_dir(root).map_err(Error::Io)?),
        None => None,
    };
    if let Some(temp) = &temp {
        command.envs(temp_env(temp));
    }
    match atroxabot_cli::spawn(&mut command) {
        Ok(child) => Ok((child, cwd.to_string_lossy().into_owned(), temp)),
        Err(error) => {
            if let Some(temp) = &temp {
                reclaim(temp);
            }
            Err(Error::Spawn(error))
        }
    }
}

impl Session {
    /// Starts the binary and returns at once; the handshake and the opening of the session happen on the reader
    /// thread, and end in an [`Event::Ready`]. Antigravity unpacks itself each time it starts, which can take a
    /// minute.
    ///
    /// `on_event` receives everything that happens, never two calls at once, possibly before this function
    /// returns: mostly on the reader threads, and on the caller's own for what a call of its brings about.
    /// The last event is [`Event::Closed`], after which the callback is dropped. It should return quickly and
    /// not panic, since nothing else is read meanwhile; sending from it is fine, [`Session::close`] would
    /// stall it for the grace period.
    ///
    /// # Errors
    /// [`Error::NotFound`] when no binary is named, [`Error::BatchScript`] for a `.cmd`/`.bat` path on Windows,
    /// [`Error::InvalidOption`] for a refused option, [`Error::Spawn`] when the binary cannot be started, and
    /// [`Error::Io`] when the first write or a reader thread fails.
    pub fn connect(options: &Options, on_event: impl FnMut(Event) + Send + 'static) -> Result<Self, Error> {
        let (mut child, cwd, temp) = launch(options, Stdio::piped())?;
        let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let callback: Callback = Box::new(on_event);
        let mut machine = Machine::new(options, cwd);
        let hello = machine.hello();
        let shared = Arc::new(Shared {
            stdin: Mutex::new(stdin),
            child: Mutex::new(child),
            machine: Mutex::new(machine),
            callback: Mutex::new(Some(callback)),
            queue: Mutex::new(VecDeque::new()),
            failure: Mutex::new(None),
            closed: AtomicBool::new(false),
            said: Mutex::new(VecDeque::new()),
            temp: Mutex::new(temp),
            dialect: options.dialect,
        });
        // From here on an early return drops the session, which stops the process.
        let session = Self { shared };

        let (stderr_open, stderr_closed) = mpsc::channel::<()>();
        let shared = Arc::clone(&session.shared);
        let spawned = thread::Builder::new().name("acp-stderr".into()).spawn(move || {
            if let Some(stderr) = stderr {
                shared.read_stderr(stderr);
            }
            drop(stderr_open);
        });
        spawned.map_err(Error::Io)?;
        let shared = Arc::clone(&session.shared);
        let spawned = thread::Builder::new().name("acp-stdout".into()).spawn(move || {
            let pipe_error = stdout.and_then(|stdout| shared.read_stdout(stdout));
            shared.finish(pipe_error, &stderr_closed);
        });
        spawned.map_err(Error::Io)?;

        session.shared.write(&hello)?;
        Ok(session)
    }

    /// Sends the user's input. It starts a turn when none runs and is put into the running one otherwise,
    /// where the agent reads it at its next step. `client_id` names the message: it comes back in the
    /// [`Event::UserMessage`] that says the message was given to the agent.
    ///
    /// While the running turn is being stopped the message waits and starts the turn after it.
    ///
    /// # Errors
    /// [`Error::InvalidOption`] for an empty input, [`Error::Closed`] after the session closed, [`Error::Io`]
    /// when the write fails.
    pub fn send(&self, input: &[Input], client_id: Option<&str>) -> Result<(), Error> {
        self.shared.command(Command::Send(message(input, client_id)?))
    }

    /// Gives the agent input in the turn that runs, and only there: an [`Event::UserMessage`] with
    /// `client_id` says so. When no turn runs, or the running one is being stopped, the input is dropped and
    /// no such event comes: it is the caller's to send again.
    ///
    /// # Errors
    /// [`Error::InvalidOption`] for an empty input, [`Error::Closed`] after the session closed, [`Error::Io`]
    /// when the write fails.
    pub fn steer(&self, input: &[Input], client_id: &str) -> Result<(), Error> {
        self.shared.command(Command::Steer(message(input, Some(client_id))?))
    }

    /// Asks the binary to stop the running turn, which ends with an [`Event::TurnCompleted`]; what the binary
    /// still asked is withdrawn ([`Event::RequestResolved`]). With no turn running it stops the commands the
    /// agent left running, if any.
    ///
    /// # Errors
    /// [`Error::Closed`] after the session closed, [`Error::Io`] when the write fails.
    pub fn interrupt(&self) -> Result<(), Error> {
        self.shared.command(Command::Interrupt)
    }

    /// Answers the [`Event::Approval`] with this `request_id`, with the nearest to `decision` that the binary
    /// offers.
    ///
    /// # Errors
    /// [`Error::UnknownRequest`] when no such approval is pending (already answered, or withdrawn as an
    /// [`Event::RequestResolved`] says), [`Error::Closed`] after the session closed, [`Error::Io`] when the
    /// write fails.
    pub fn respond(&self, request_id: &str, decision: Decision) -> Result<(), Error> {
        self.shared.reply(|machine| machine.respond(request_id, decision))
    }

    /// Answers the [`Event::Question`] with this `request_id`: one answer for each of its questions, in order,
    /// each a choice named by its id or by its text (several of a question that takes several, separated by
    /// `, `); `None` leaves it unanswered, which the agent is told. Where the agent takes words of the user's own
    /// for an answer (Grok), an answer that is none of the choices goes as those words.
    ///
    /// # Errors
    /// [`Error::UnknownRequest`] when no such question is pending, or an answer is none of its choices where only
    /// a choice is taken (the question then stays), [`Error::Closed`] after the session closed, [`Error::Io`]
    /// when the write fails.
    pub fn answer(&self, request_id: &str, answers: Option<&[String]>) -> Result<(), Error> {
        self.shared.reply(|machine| machine.answer(request_id, answers))
    }

    /// Changes the model and the level of thinking the following turns run with; `None` leaves them as they
    /// are. They are set as the next turn starts: a message put into a running turn does not change them.
    pub fn retune(&self, model: Option<String>, effort: Option<String>) {
        lock(&self.shared.machine).retune(model, effort);
    }

    /// Ends the session: closes the binary's input, waits up to five seconds for it to exit by itself, then kills
    /// it. Idempotent, never panics, and returns within about fifteen seconds at worst (normally well under one).
    ///
    /// [`Event::Closed`] is delivered by the reader thread, usually moments after this returns; events already on
    /// their way may still arrive before it.
    pub fn close(&self) {
        let shared = &self.shared;
        shared.closed.store(true, Ordering::Relaxed);
        stop(&shared.stdin, &shared.child, GRACE);
    }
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

    /// Carries out what the machine made of a line or a command: writes its lines and queues its events.
    /// Called with the machine still locked, so that nothing overtakes it.
    fn carry(&self, output: Output) -> Result<(), Error> {
        let mut written = Ok(());
        for line in &output.lines {
            // The first failure is the one to tell; after it the process is going away.
            let result = self.write(line);
            written = written.and(result);
        }
        lock(&self.queue).extend(output.events);
        if let Some(why) = output.fatal {
            // Nothing was begun that the binary would have to save: it is ended at once.
            self.closed.store(true, Ordering::Relaxed);
            *lock(&self.failure) = Some(why);
            *lock(&self.stdin) = None;
            let _ = lock(&self.child).kill();
        }
        written
    }

    /// Gives the callback what is queued, unless another thread is at it: that one gives it this too.
    fn deliver(&self) {
        loop {
            let mut callback = match self.callback.try_lock() {
                Ok(callback) => callback,
                Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
                Err(TryLockError::WouldBlock) => return,
            };
            loop {
                let next = lock(&self.queue).pop_front();
                let Some(event) = next else { break };
                let last = matches!(event, Event::Closed { .. });
                if let Some(callback) = callback.as_mut() {
                    callback(event);
                }
                if last {
                    *callback = None;
                }
            }
            drop(callback);
            // What was queued between the last look and the letting go would otherwise wait for the next event.
            if lock(&self.queue).is_empty() {
                return;
            }
        }
    }

    /// Does what the caller asks, now or once it can be done.
    fn command(&self, command: Command) -> Result<(), Error> {
        if self.closed.load(Ordering::Relaxed) {
            return Err(Error::Closed);
        }
        let done = {
            let mut machine = lock(&self.machine);
            let output = machine.command(command);
            self.carry(output)
        };
        self.deliver();
        done
    }

    /// Writes the answer to a request of the binary, as `answer` makes it.
    fn reply(&self, answer: impl FnOnce(&mut Machine) -> Result<Value, Error>) -> Result<(), Error> {
        if self.closed.load(Ordering::Relaxed) {
            return Err(Error::Closed);
        }
        let mut machine = lock(&self.machine);
        self.write(&answer(&mut machine)?)
    }

    /// Takes one line of the binary's output: writes what it calls for, then reports what it says.
    fn handle(&self, line: &str) {
        {
            let mut machine = lock(&self.machine);
            let output = machine.receive(line);
            // A failed write means the process is going away; `Closed` will say so.
            let _ = self.carry(output);
        }
        self.deliver();
    }

    /// Reads the binary's output until it ends. Returns the read error, if that is what ended it.
    fn read_stdout(&self, stdout: impl Read) -> Option<String> {
        let mut reader = BufReader::new(stdout);
        loop {
            match read_line(&mut reader, MAX_LINE) {
                Ok(Line::Text(line)) => self.handle(&line),
                Ok(Line::TooLong) => {
                    lock(&self.queue).push_back(Event::Warning(format!("dropped a line longer than {MAX_LINE} bytes")));
                    self.deliver();
                }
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
                    let line = strip_ansi(line.trim_end());
                    if line.is_empty() {
                        continue;
                    }
                    if parse::is_sign_in_link(&line) {
                        // It waits for a sign-in in a browser: one it was asked for, or the session cannot
                        // open, as for the same line on its output. The link is not passed on: it is the
                        // start of a sign-in.
                        {
                            let mut machine = lock(&self.machine);
                            let mut output = Output::default();
                            machine.sign_in_link(&mut output);
                            let _ = self.carry(output);
                        }
                        self.deliver();
                    } else {
                        keep_said(&mut lock(&self.said), &line);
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
        // It is gone: so is what it unpacked, which a killed one leaves behind.
        if let Some(temp) = lock(&self.temp).take() {
            reclaim(&temp);
        }
        // Let the last error lines through first; bounded, because a grandchild may keep that pipe open.
        let _ = stderr_closed.recv_timeout(Duration::from_secs(1));
        let failure = lock(&self.failure).take();
        let error = failure.or_else(|| exit_error(self.dialect.name(), pipe_error, exit_code, &self.said, &UNTELLING));
        self.closed.store(true, Ordering::Relaxed);
        *lock(&self.stdin) = None;
        lock(&self.machine).close();
        lock(&self.queue).push_back(Event::Closed { exit_code, error });
        self.deliver();
    }
}

/// The user's input, read and ready to send: pictures are read here, off the protocol's state.
fn message(input: &[Input], client_id: Option<&str>) -> Result<Message, Error> {
    if input.is_empty() {
        return Err(Error::InvalidOption("there is nothing to send".into()));
    }
    let part = |part: &Input| match part {
        Input::Text(text) => Part::Text(text.clone()),
        Input::LocalImage(path) => {
            let named = path.to_string_lossy().into_owned();
            match picture(path) {
                Some((mime, data)) => Part::Image { mime, data, path: named },
                // Not a picture the binary reads: the agent is told where the file is.
                None => Part::Text(format!("[picture: {named}]")),
            }
        }
    };
    Ok(Message { parts: input.iter().map(part).collect(), client_id: client_id.map(str::to_owned) })
}

/// The file at `path` as a picture to send along: its media type and its bytes in base64. `None` for a kind of
/// file the binary does not take as a picture, one too large, or one that cannot be read.
fn picture(path: &Path) -> Option<(&'static str, String)> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let mime = match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        _ => return None,
    };
    let size = std::fs::metadata(path).ok()?.len();
    if size == 0 || size > MAX_PICTURE {
        return None;
    }
    let mut bytes = Vec::new();
    // The file may have grown since it was measured.
    std::fs::File::open(path).ok()?.take(MAX_PICTURE + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_PICTURE).then(|| (mime, base64(&bytes)))
}

/// What an agent offers for an account: its models, how hard each can think and the commands it takes, and the
/// id of the session it opened to say so. Starts the binary, opens a session in [`Options::cwd`] without sending
/// it a message, so nothing of the account's quota is used, and ends it. The binary may keep that empty session
/// among the account's conversations (the caller may remove it, by the id returned), and Antigravity makes
/// `.gemini` and `.agents` folders in the working directory: give it a folder of no account. Waits at most
/// `timeout` in all; Antigravity alone can take a minute to start.
///
/// # Errors
/// The binary could not be started ([`Error::NotFound`], [`Error::BatchScript`], [`Error::InvalidOption`],
/// [`Error::Spawn`], [`Error::Io`]), or ended first, refused or did not answer in time ([`Error::NoInfo`]). An
/// account that is not signed in is no error: [`Info::signed_in`] says so.
pub fn info(options: &Options, timeout: Duration) -> Result<(Info, Option<String>), Error> {
    let (mut probe, cwd) = Probe::start(options, timeout)?;
    // The process is ended (the probe dropped) before the caller hears of the session: what it kept of it is
    // written by then.
    probe.ask_all(options, &cwd).map_err(Error::NoInfo)
}

/// What an agent answered to one of its slash commands ([`command`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answered {
    /// The binary's version, e.g. `1.6.3`.
    pub version: String,
    /// Whether the binary is signed in. When it is not, nothing was asked.
    pub signed_in: bool,
    /// What it answered; `None` when it does not offer the command, which was not sent then: the words would
    /// have been a message to the model.
    pub text: Option<String>,
}

/// Asks an agent one of its own slash commands (`name`, without the slash), one it answers by itself without a
/// turn of the model, in a session opened for it as [`info`] opens one, and returns what it wrote and the id of
/// that session. The command is sent only to a binary that offers it. Waits at most `timeout` in all.
///
/// # Errors
/// As [`info`]. An account that is not signed in is no error: [`Answered::signed_in`] says so.
pub fn command(options: &Options, name: &str, timeout: Duration) -> Result<(Answered, Option<String>), Error> {
    let (mut probe, cwd) = Probe::start(options, timeout)?;
    probe.ask_command(options, &cwd, name).map_err(Error::NoInfo)
}

/// Starts the binary `options` name for a [`Probe`] and the threads that read it.
fn listen(options: &Options) -> Result<(Child, String, Option<PathBuf>, mpsc::Receiver<Heard>), Error> {
    let (mut child, cwd, temp) = launch(options, Stdio::piped())?;
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let (sender, heard) = mpsc::channel();
    let links = sender.clone();
    let reading = thread::Builder::new().name("acp-info".into()).spawn(move || {
        let Some(stdout) = stdout else { return };
        let mut reader = BufReader::new(stdout);
        while let Ok(line) = read_line(&mut reader, MAX_LINE) {
            let heard = match line {
                Line::Text(line) => match parse::parse_line(&line) {
                    Incoming::Response { id, outcome } => Heard::Answer(id, outcome),
                    Incoming::SignInLink => Heard::SignInLink,
                    Incoming::Notification { method, params } if method == "session/update" => {
                        let update = field(&params, "update");
                        match text(update, "sessionUpdate").as_str() {
                            "available_commands_update" => Heard::Commands(parse::commands(update)),
                            "agent_message_chunk" => match parse::block_text(field(update, "content")) {
                                Some(text) => Heard::Said(text),
                                None => continue,
                            },
                            _ => continue,
                        }
                    }
                    // Requests of the binary get no answer here: none is expected without a message.
                    _ => continue,
                },
                Line::TooLong => continue,
                Line::End => break,
            };
            if sender.send(heard).is_err() {
                return;
            }
        }
        let _ = sender.send(Heard::Ended);
    });
    let reading = reading.and_then(|_| {
        thread::Builder::new().name("acp-info-errors".into()).spawn(move || {
            let Some(stderr) = stderr else { return };
            listen_for_links(stderr, &links);
        })
    });
    if let Err(error) = reading {
        let mut stdin = child.stdin.take();
        dismiss(&mut child, &mut stdin);
        if let Some(temp) = temp {
            reclaim(&temp);
        }
        return Err(Error::Io(error));
    }
    Ok((child, cwd, temp, heard))
}

/// Tells `heard` of every sign-in link in what the binary writes to its standard error, until that ends.
fn listen_for_links(stderr: impl Read, heard: &mpsc::Sender<Heard>) {
    let mut reader = BufReader::new(stderr);
    while let Ok(line @ (Line::Text(_) | Line::TooLong)) = read_line(&mut reader, MAX_LINE) {
        if matches!(line, Line::Text(line) if parse::is_sign_in_link(&strip_ansi(&line))) {
            let _ = heard.send(Heard::SignInLink);
        }
    }
}

/// What the reader threads of a [`Probe`] pass on.
enum Heard {
    /// The answer to a request, by its id.
    Answer(u64, Result<Value, Refusal>),
    /// The slash commands the binary takes.
    Commands(Vec<SlashCommand>),
    /// The agent's words.
    Said(String),
    /// The binary waits for a sign-in in a browser.
    SignInLink,
    /// The binary's output ended.
    Ended,
}

/// An agent process that is only asked questions.
struct Probe {
    child: Child,
    stdin: Option<ChildStdin>,
    /// What the reader threads pass on.
    heard: mpsc::Receiver<Heard>,
    next_id: u64,
    /// When to give up; `None` never.
    deadline: Option<Instant>,
    /// The slash commands the binary said it takes.
    commands: Vec<SlashCommand>,
    /// What the agent said since it was last asked something, up to [`MAX_SAID`].
    said: String,
    /// The process's own temporary folder, removed once it has ended.
    temp: Option<PathBuf>,
    /// Which agent it is.
    dialect: Dialect,
}

/// What a session opened by a [`Probe`] is like: what the binary can do, and the answer that opened it (`None`:
/// the binary is not signed in).
type Opened = (parse::Abilities, Option<Value>);

impl Probe {
    /// Starts the binary `options` name; what is asked of it has `timeout` in all. Returns the folder its
    /// session works in too. The process is ended when the probe is dropped.
    fn start(options: &Options, timeout: Duration) -> Result<(Self, String), Error> {
        let deadline = Instant::now().checked_add(timeout);
        let (mut child, cwd, temp, heard) = listen(options)?;
        let stdin = child.stdin.take();
        let (commands, said, dialect) = (Vec::new(), String::new(), options.dialect);
        Ok((Self { child, stdin, heard, next_id: 1, deadline, commands, said, temp, dialect }, cwd))
    }

    /// Opens a session in `cwd`.
    fn open(&mut self, options: &Options, cwd: &str) -> Result<Opened, String> {
        let said = |refusal: Refusal| refusal.message;
        let can = parse::abilities(&self.ask("initialize", initialize_params(options)).map_err(said)?);
        let open = json!({"cwd": cwd, "mcpServers": []});
        let mut opened = self.ask("session/new", open.clone());
        // It is asked to use the sign-in it has, where the caller allows that, as a session is.
        let method = options.authenticate.as_ref().filter(|method| !method.trim().is_empty());
        if let (Err(refusal), Some(method)) = (&opened, method)
            && refusal.needs_sign_in()
        {
            opened = self.ask("authenticate", json!({"methodId": method})).and_then(|_| self.ask("session/new", open));
        }
        match opened {
            Ok(opened) => Ok((can, Some(opened))),
            Err(refusal) if refusal.needs_sign_in() => Ok((can, None)),
            Err(refusal) => Err(said(refusal)),
        }
    }

    /// The question of [`command`], and the id of the session it was asked in.
    fn ask_command(&mut self, options: &Options, cwd: &str, name: &str) -> Result<(Answered, Option<String>), String> {
        let (can, opened) = self.open(options, cwd)?;
        let version = can.version;
        let Some(opened) = opened else {
            return Ok((Answered { version, ..Answered::default() }, None));
        };
        let session = opt_text(&opened, "sessionId").ok_or("it opened a session without naming it")?;
        self.hear_commands();
        if !self.commands.iter().any(|command| command.name == name) {
            return Ok((Answered { version, signed_in: true, text: None }, Some(session)));
        }
        self.said.clear();
        let prompt = json!([{"type": "text", "text": format!("/{name}")}]);
        self.ask("session/prompt", json!({"sessionId": session, "prompt": prompt})).map_err(|no| no.message)?;
        let text = Some(std::mem::take(&mut self.said));
        Ok((Answered { version, signed_in: true, text }, Some(session)))
    }

    /// Waits a moment for the binary to name its slash commands, unless it did.
    fn hear_commands(&mut self) {
        let naming = Instant::now().checked_add(NAMING);
        let until = match (self.deadline, naming) {
            (Some(deadline), Some(naming)) => deadline.min(naming),
            (deadline, naming) => match deadline.or(naming) {
                Some(until) => until,
                None => return,
            },
        };
        while self.commands.is_empty() {
            match self.heard.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(Heard::Commands(commands)) => self.commands = commands,
                Ok(Heard::Answer(..) | Heard::Said(_) | Heard::SignInLink) => {}
                Ok(Heard::Ended) | Err(_) => return,
            }
        }
    }

    /// The questions of [`info`], in order, and the id of the session they were asked in.
    fn ask_all(&mut self, options: &Options, cwd: &str) -> Result<(Info, Option<String>), String> {
        let (can, opened) = self.open(options, cwd)?;
        let Some(opened) = opened else {
            return Ok((Info { version: can.version, ..Info::default() }, None));
        };
        let session = opt_text(&opened, "sessionId").ok_or("it opened a session without naming it")?;
        let mut settings = Settings::of(&opened);
        let catalog = settings.catalog.clone();
        let mut efforts: Vec<(String, Vec<Effort>)> = Vec::new();
        let mut note = |settings: &Settings| {
            let (model, levels) = (&settings.catalog.model, &settings.catalog.efforts);
            if !levels.is_empty() && efforts.iter().all(|(known, _)| known != model) {
                efforts.push((model.clone(), levels.clone()));
            }
        };
        note(&settings);
        // A model says how hard it can think only while it is the one in use: each is chosen in turn. The
        // session is thrown away, so the last one stays chosen.
        if let Some(option) = settings.model_option.clone() {
            for model in catalog.models.iter().filter(|model| model.id != catalog.model).take(MAX_MODELS) {
                let params = json!({"sessionId": session, "configId": option, "value": model.id});
                // One that cannot be chosen, or the time running out, leaves what is known so far.
                match self.ask("session/set_config_option", params) {
                    Ok(answer) => {
                        settings.catalog.model.clone_from(&model.id);
                        settings.update(field(&answer, "configOptions"));
                        note(&settings);
                    }
                    Err(refusal) if refusal.code == 0 => break,
                    Err(_) => {}
                }
            }
        }
        let commands = std::mem::take(&mut self.commands);
        Ok((Info { version: can.version, signed_in: true, catalog, efforts, commands }, Some(session)))
    }

    fn write(&mut self, message: &Value) -> Result<(), String> {
        let stdin = self.stdin.as_mut().ok_or("it stopped before answering")?;
        write_line(stdin, message).map_err(|error| error.to_string())
    }

    /// Sends a request and waits for its answer. A refusal of code zero is none of the binary's: it did not
    /// answer.
    fn ask(&mut self, method: &str, params: Value) -> Result<Value, Refusal> {
        let silent = |why: &str| Refusal { code: 0, message: why.to_owned() };
        let id = self.next_id;
        self.next_id += 1;
        self.write(&request_line(method, id, params)).map_err(|why| silent(&why))?;
        loop {
            let left =
                self.deadline.map_or(Duration::MAX, |deadline| deadline.saturating_duration_since(Instant::now()));
            match self.heard.recv_timeout(left) {
                Ok(Heard::Answer(answered, outcome)) if answered == id => {
                    return outcome.map_err(|refusal| Refusal {
                        code: refusal.code,
                        message: format!("{method}: {}", refusal.message),
                    });
                }
                Ok(Heard::Answer(..)) => {}
                Ok(Heard::Commands(commands)) => self.commands = commands,
                Ok(Heard::Said(text)) => {
                    if self.said.len() + text.len() <= MAX_SAID {
                        self.said.push_str(&text);
                    }
                }
                Ok(Heard::SignInLink) => {
                    return Err(Refusal { code: AUTH_REQUIRED, message: not_signed_in(self.dialect) });
                }
                Err(RecvTimeoutError::Timeout) => return Err(silent("it did not answer in time")),
                Ok(Heard::Ended) | Err(RecvTimeoutError::Disconnected) => {
                    return Err(silent("it stopped before answering"));
                }
            }
        }
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        dismiss(&mut self.child, &mut self.stdin);
        if let Some(temp) = self.temp.take() {
            reclaim(&temp);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::AtomicUsize;

    use super::*;

    #[test]
    fn only_pictures_the_binary_reads_are_sent_along() {
        let dir = std::env::temp_dir().join(format!("atroxabot-acp-picture-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("a.PNG");
        std::fs::write(&png, b"abc").unwrap();
        assert_eq!(picture(&png), Some(("image/png", "YWJj".to_owned())));
        let gif = dir.join("a.gif");
        std::fs::write(&gif, b"abc").unwrap();
        assert_eq!(picture(&gif), None);
        let empty = dir.join("empty.jpg");
        std::fs::write(&empty, b"").unwrap();
        assert_eq!(picture(&empty), None);
        assert_eq!(picture(&dir.join("missing.png")), None);

        let input = [Input::Text("look".into()), Input::LocalImage(png.clone()), Input::LocalImage(gif.clone())];
        let message = message(&input, Some("m1")).unwrap();
        assert_eq!(message.client_id.as_deref(), Some("m1"));
        assert_eq!(message.parts.len(), 3);
        assert!(matches!(&message.parts[1], Part::Image { mime: "image/png", data, .. } if data == "YWJj"));
        assert_eq!(message.parts[2], Part::Text(format!("[picture: {}]", gif.display())));
        assert!(matches!(super::message(&[], None), Err(Error::InvalidOption(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A session's shared state around a process that does nothing, to drive the delivery of events.
    fn shared(callback: Callback) -> Option<Arc<Shared>> {
        // Any program that starts and ends will do; the test is skipped where there is none.
        let program = if cfg!(windows) { "cmd" } else { "true" };
        let mut command = std::process::Command::new(program);
        if cfg!(windows) {
            command.args(["/C", "exit"]);
        }
        let child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()?;
        Some(Arc::new(Shared {
            stdin: Mutex::new(None),
            child: Mutex::new(child),
            machine: Mutex::new(Machine::new(&Options::default(), "/work".to_owned())),
            callback: Mutex::new(Some(callback)),
            queue: Mutex::new(VecDeque::new()),
            failure: Mutex::new(None),
            closed: AtomicBool::new(false),
            said: Mutex::new(VecDeque::new()),
            temp: Mutex::new(None),
            dialect: Dialect::Antigravity,
        }))
    }

    #[test]
    fn events_queued_from_inside_the_callback_follow_without_waiting_for_themselves() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let slot: Arc<Mutex<Option<Arc<Shared>>>> = Arc::new(Mutex::new(None));
        let (log, inner) = (Arc::clone(&seen), Arc::clone(&slot));
        let callback: Callback = Box::new(move |event| {
            let first = matches!(&event, Event::Warning(text) if text == "first");
            lock(&log).push(event);
            if first {
                // What a call from inside the callback brings about: queued, and delivered after this one.
                let shared = lock(&inner).clone().unwrap();
                lock(&shared.queue).push_back(Event::TurnStarted);
                shared.deliver();
                assert_eq!(lock(&log).len(), 1, "not delivered inside itself");
            }
        });
        let Some(shared) = shared(callback) else { return };
        *lock(&slot) = Some(Arc::clone(&shared));
        lock(&shared.queue).push_back(Event::Warning("first".into()));
        shared.deliver();
        assert_eq!(*lock(&seen), [Event::Warning("first".into()), Event::TurnStarted]);
        // After the last event the callback is gone, and what comes later is not delivered.
        lock(&shared.queue).push_back(Event::Closed { exit_code: Some(0), error: None });
        lock(&shared.queue).push_back(Event::TurnStarted);
        shared.deliver();
        assert_eq!(lock(&seen).len(), 3);
        assert!(lock(&shared.callback).is_none());
        *lock(&slot) = None;
    }

    #[test]
    fn a_sign_in_link_means_the_same_on_either_output() {
        let link = "Open the following link to authenticate the ACP server: https://accounts.google.com/x\n";
        // What a session hears of the link on standard error, asked to sign in (`true`) or not.
        let heard = |asked: bool| {
            let seen = Arc::new(Mutex::new(Vec::new()));
            let slot: Arc<Mutex<Option<Arc<Shared>>>> = Arc::new(Mutex::new(None));
            let (log, inner) = (Arc::clone(&seen), Arc::clone(&slot));
            let shared = shared(Box::new(move |event| {
                let free = lock(&inner).as_ref().is_some_and(|shared| shared.machine.try_lock().is_ok());
                assert!(free, "the callback may ask something of the session");
                lock(&log).push(event);
            }))?;
            *lock(&slot) = Some(Arc::clone(&shared));
            let options = Options { authenticate: Some("oauth-personal".into()), ..Options::default() };
            let mut machine = Machine::new(&options, "/work".to_owned());
            machine.hello();
            if asked {
                machine.receive(r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#);
                let refused = r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"Authentication required"}}"#;
                let out = machine.receive(refused);
                assert_eq!(text(&out.lines[0], "method"), "authenticate");
            }
            *lock(&shared.machine) = machine;
            shared.read_stderr(link.as_bytes());
            *lock(&slot) = None;
            let events = std::mem::take(&mut *lock(&seen));
            Some((events, lock(&shared.failure).is_some()))
        };
        let (Some(asked), Some(unasked)) = (heard(true), heard(false)) else { return };
        // Asked to sign in it shows Google's page: the session waits for the user to be through with it.
        assert_eq!(asked, (vec![Event::SigningIn], false));
        // A link nobody asked for is a session that cannot open.
        assert_eq!(unasked, (vec![Event::SignInRequired], true));
        // The question what an account offers hears of it too.
        let (sender, heard) = mpsc::channel();
        listen_for_links(format!("starting\n{link}").as_bytes(), &sender);
        assert!(matches!(heard.try_recv(), Ok(Heard::SignInLink)) && heard.try_recv().is_err());
    }

    #[test]
    fn events_from_many_threads_all_arrive_one_at_a_time() {
        let (count, inside) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let (counted, busy) = (Arc::clone(&count), Arc::clone(&inside));
        let callback: Callback = Box::new(move |_| {
            assert!(!busy.swap(true, Ordering::SeqCst), "two calls at once");
            counted.fetch_add(1, Ordering::SeqCst);
            busy.store(false, Ordering::SeqCst);
        });
        let Some(shared) = shared(callback) else { return };
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let shared = Arc::clone(&shared);
                thread::spawn(move || {
                    for _ in 0..500 {
                        lock(&shared.queue).push_back(Event::TurnStarted);
                        shared.deliver();
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(count.load(Ordering::SeqCst), 4000);
        assert!(lock(&shared.queue).is_empty());
    }

    #[test]
    fn options_are_checked_before_anything_is_started() {
        let missing = std::env::temp_dir().join("atroxabot-no-such-dir");
        let binary = missing.join("agy.exe");
        assert!(matches!(Session::connect(&Options::default(), |_| {}), Err(Error::NotFound)));
        let options = Options { program: binary.clone(), ..Options::default() };
        assert!(matches!(Session::connect(&options, |_| {}), Err(Error::Spawn(_))));
        assert!(matches!(info(&options, Duration::from_secs(1)), Err(Error::Spawn(_))));
        let options = Options { program: binary, cwd: Some(missing), ..Options::default() };
        assert!(matches!(Session::connect(&options, |_| {}), Err(Error::InvalidOption(_))));
        if cfg!(windows) {
            let options = Options { program: PathBuf::from("C:\\bin\\agy.cmd"), ..Options::default() };
            assert!(matches!(Session::connect(&options, |_| {}), Err(Error::BatchScript(_))));
        }
    }
}
