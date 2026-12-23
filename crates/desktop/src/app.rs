//! Application state, event routing and background work.
//!
//! Threading model: the winit thread owns all state and renders. Model
//! requests, tools, the agents' processes, voice calls, dialogs and
//! file reads run on other threads that report back through
//! [`WorkerEvent`]s posted to the event loop, and every file the app writes
//! goes through one [`Writer`] thread, so the UI never blocks.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use arboard::Clipboard;
use atroxabot_core::git;
use atroxabot_core::notes;
use atroxabot_core::skills::{self, Library, Skill};
use atroxabot_core::stats::{self, Ledger, Record};
use atroxabot_core::tools::{Jobs, Workspace};
use atroxabot_core::update;
use atroxabot_core::worktree;
use atroxabot_core::{
    AcpAgent, AcpError, AcpInfo, Agent, AgentEvent, ApiEngine, Balance, ClaudeAgent, ClaudeError, ClaudeInfo,
    ClaudeMcpServer, Client, CodexAgent, CodexError, CodexInfo, Config, Connection, ConnectionKind, Control, Error,
    FollowUp, Kept, KnownModels, Limits, McpHub, McpServer, Model, PlanCheck, PlanError, Records, SearchHit, Sender,
    Session, SessionStore, SessionSummary, Verdict,
};
use atroxabot_voice::{Call, CallEvent, CallOptions, DictationEvent, VoiceConfig};
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::keyboard::Key;
use winit::window::{CursorIcon, Theme, UserAttentionType, Window};

use crate::cores;
use crate::gpu::{Frame, GpuError, Instance, Renderer};
use crate::image::{self, ImageAtlas, ImageKey};
use crate::log;
use crate::notice::{Leads, Notice, Standing, When};
use crate::paint::{Painter, Rect};
use crate::pill::{Floating, Tools};
use crate::platform;
use crate::shell::{Cli, Shell};
use crate::sight::{self, Sight};
use crate::speech::{Fetched, Speak, SpeechEvent, Voice};
use crate::text::{Fonts, GlyphAtlas};
use crate::theme::{Palette, Scheme};
use crate::titlebar::{self, Command, Grab};
use crate::tray::{CloseAction, Tray, TrayEvent};
use crate::ui::{Ui, copy};

/// Length of the cross-fade when the colour scheme changes.
const THEME_FADE_SECS: f32 = 0.25;
/// Window size on first start, in logical pixels.
const WINDOW_SIZE: (u32, u32) = (1240, 820);
/// Smallest window size, in logical pixels.
const MIN_WINDOW_SIZE: (u32, u32) = (820, 560);
/// Interface zoom limits, in percent.
const ZOOM: (u16, u16) = (50, 200);
/// How far one press of Ctrl/Cmd + or - zooms, in percent.
const ZOOM_STEP: u16 = 10;
/// Wait between attempts to bring the GPU back after it was lost.
const GPU_RETRY: Duration = Duration::from_secs(2);
/// Wait before drawing again when a frame could not be shown (a hidden or
/// busy surface) while something moves: not at once, which would spin.
const SKIPPED_RETRY: Duration = Duration::from_millis(100);
/// How often a working agent's face is drawn at the least, in frames a second, when nothing else moves.
/// Its glow, the dot going round a running tool and the dots of an answer on its way move slowly, and by
/// whole pixels: thirty frames a second show them as well as more would, and every one of them is the
/// whole window drawn again.
const BUSY_FPS: f64 = 30.0;
/// How often what an agent says is drawn at the least, in frames a second, while it arrives: its words
/// come many times a second, and its subagents' doings more often still. A frame for each would be drawn
/// at every refresh of a fast screen. (What scrolls after the words is drawn at every refresh anyway.)
const STREAM_FPS: f64 = 60.0;
/// The least time between two frames while the window does not have the keyboard and the mouse is elsewhere:
/// whoever looks at it then watches, and thirty frames a second show what an agent does.
const UNFOCUSED_FRAME: Duration = Duration::from_millis(33);
/// The same while other windows cover it all. Nothing would be drawn at all, were it not that a window
/// wrongly taken for covered would then stand still for good.
const COVERED_FRAME: Duration = Duration::from_secs(1);
/// How long it is believed what was seen of the window, and how soon a covered one is looked at again:
/// nothing says when it is uncovered.
const LOOK: Duration = Duration::from_millis(250);

/// How soon after a notification Windows' word that one left the screen is about the one
/// before it, which the new one pushed out: a notification stays for seconds.
const NOTICE_SETTLES: Duration = Duration::from_secs(2);

/// Results delivered from other threads.
pub enum WorkerEvent {
    /// Something happened in the turn of a session.
    Agent {
        /// The session's id.
        session: String,
        /// Which of the session's engines it came from ([`App::renew`]).
        generation: u64,
        /// What happened.
        event: AgentEvent,
    },
    /// A connection's model list arrived.
    Models {
        /// The connection's id.
        connection: String,
        /// The models, or why they could not be listed.
        result: Result<Vec<Model>, Error>,
    },
    /// A session's messages were read from disk.
    SessionLoaded {
        /// The session's id.
        session: String,
        /// The session (boxed: it dwarfs the other events) with what the writer needs to add to its
        /// files rather than write them again, or why it could not be read.
        result: Result<Box<(Session, Kept)>, Error>,
    },
    /// What a lead asked to see of the sessions was read.
    Looked {
        /// The lead's session.
        session: String,
        /// The call that asked.
        ask: String,
        /// What it says, or why there is nothing.
        found: Result<String, String>,
    },
    /// Something happened on the voice call.
    Call(CallEvent),
    /// Something came of speaking to the app: a dictation, a model's download, the user's keys.
    Speech(SpeechEvent),
    /// The folder picker closed with this folder, if any.
    FolderPicked(Option<String>),
    /// The file picker closed with these files to send along, if any.
    FilesPicked(Vec<String>),
    /// The picture picker closed with this image file, if any.
    PicturePicked(Option<String>),
    /// Claude Code said (or could not say) what a Claude account offers.
    ClaudeInfo {
        /// The account's connection id.
        connection: String,
        /// Its models and who is signed in, or why it could not be asked.
        result: Result<ClaudeInfo, ClaudeError>,
    },
    /// Codex said (or could not say) what a Codex account offers.
    CodexInfo {
        /// The account's connection id.
        connection: String,
        /// Its models and who is signed in, or why it could not be asked.
        result: Result<CodexInfo, CodexError>,
    },
    /// Antigravity or Grok Build said (or could not say) what one of its accounts offers.
    AcpInfo {
        /// The account's connection id.
        connection: String,
        /// Its models and whether it is signed in, or why it could not be asked.
        result: Result<AcpInfo, AcpError>,
    },
    /// Claude Code or Antigravity said (or could not say) where an account's plan limits stand.
    LimitsChecked {
        /// The account's connection id.
        connection: String,
        /// Its plan's windows, or why it could not say.
        result: Result<PlanCheck, PlanError>,
    },
    /// An API provider said (or could not say) what its account has left to spend.
    BalanceChecked {
        /// The provider's connection id.
        connection: String,
        /// What is left (`None` from a provider that tells none), or why it could not say.
        result: Result<Option<Balance>, Error>,
    },
    /// Claude Code said (or could not say) which MCP servers a Claude account's sessions get.
    Connectors {
        /// The account's connection id.
        connection: String,
        /// The servers and how each is doing, or why it could not be asked.
        result: Result<Vec<ClaudeMcpServer>, ClaudeError>,
    },
    /// Sessions whose messages hold the searched text.
    SearchResults {
        /// The search they answer, to drop a late one.
        generation: u64,
        /// The sessions.
        hits: Vec<SearchHit>,
    },
    /// Every session's usage was read, for the statistics.
    Stats(Box<Ledger>),
    /// Git answered about a folder.
    Git {
        /// The folder.
        folder: String,
        /// What came of it.
        report: git::Report,
    },
    /// A skill library job is done.
    Skills(skills::Report),
    /// Something asked about the sessions' worktrees is done.
    Worktree(worktree::Report),
    /// A session's Claude Code answered a change of model or effort: the message that waited for it goes.
    Retuned {
        /// The session.
        session: String,
        /// Whether it took the change; why not, otherwise.
        outcome: Result<(), String>,
    },
    /// A session's worktree is ready for the message that waited for it (or could not be made).
    WorktreeReady {
        /// The message that waits.
        pending: Box<Pending>,
        /// The engine it was to go to ([`App::renew`]): a newer one means it was given up.
        generation: u64,
        /// The worktree and the hold on it, or why there is none.
        prepared: Result<worktree::Prepared, String>,
    },
    /// A folder's files were listed, for naming one in a message.
    Files {
        /// The folder.
        folder: String,
        /// Its files, relative to it.
        files: Vec<String>,
    },
    /// A thumbnail was decoded (or could not be).
    Thumbnail(ImageKey, Result<image::Pixels, String>),
    /// Something went wrong out of sight: what to tell the user.
    Problem(String),
    /// Whether the system asks for less motion ([`platform::reduce_motion`]).
    Motion(bool),
    /// Which of the accounts' tools are on disk.
    Tools([(Cli, bool); 4]),
    /// The tray icon was clicked, or another start of the app asks for the window.
    Tray(TrayEvent),
    /// What looking for an update or downloading one came to, or how far a download is.
    Update(update::Report),
    /// The app is to close: a new version is in place and starts once it has.
    Quit,
}

/// A message on its way to an engine: what [`Action::Send`] carries.
pub struct Pending {
    agent: Agent,
    connection: Connection,
    model: Option<Box<Model>>,
    session: Session,
    text: String,
}

/// Something the interface wants done that needs a thread, a file or a device.
pub enum Action {
    /// Answer the latest prompt of `session`.
    Send {
        /// Who answers.
        agent: Box<Agent>,
        /// What it thinks through.
        connection: Box<Connection>,
        /// The model's prices and context window, when listed.
        model: Option<Box<Model>>,
        /// The session, with the prompt already in it.
        session: Box<Session>,
        /// The prompt as an account's process is sent it.
        text: String,
    },
    /// Stop the turn of this session, with what was sent to it meanwhile.
    Stop(String),
    /// Stop the step in progress in this session, so the agent reads at once
    /// what was sent to it meanwhile (it is answered next).
    Interrupt(String),
    /// Let go of whatever runs this session's turn, which the shell ended itself: it was asked to stop and
    /// did not. Nothing it still says is heard, and an account's process is closed.
    Abandon(String),
    /// Ask this session's account to guess the user's next message, where it guesses only when asked
    /// (Codex). The guess comes back as an [`AgentEvent::Suggestion`].
    Suggest(String),
    /// Hand a message the user sent while it works to the turn of a session.
    FollowUp {
        /// The session's id.
        session: String,
        /// The message.
        message: Box<FollowUp>,
    },
    /// Ask for a message back that the turn of a session was handed. The answer comes as an
    /// [`AgentEvent::Returned`].
    TakeBack {
        /// The session's id.
        session: String,
        /// The message's id.
        id: String,
    },
    /// Answer an approval of a session's turn.
    Decide {
        /// The session's id.
        session: String,
        /// The approval's id.
        ask: String,
        /// The answer.
        verdict: Verdict,
    },
    /// Read what an agent's lead asked to see of the sessions, and answer its call.
    Look {
        /// The lead's session.
        session: String,
        /// The call's id.
        ask: String,
        /// What to look for.
        look: Box<atroxabot_core::lead::Look>,
    },
    /// Summarise the conversation of an API session now (`/compact`).
    Compact {
        /// Who summarises.
        agent: Box<Agent>,
        /// What it thinks through.
        connection: Box<Connection>,
        /// The model's prices and context window, when listed.
        model: Option<Box<Model>>,
        /// The session.
        session: Box<Session>,
    },
    /// End the agent's process (Claude Code, Codex, Antigravity, Grok Build) of this session, if it has one.
    CloseLive(String),
    /// Forget what the user allowed for the rest of this API session: another agent goes on with it.
    ForgetApprovals(String),
    /// Stop the commands an API session's agent left running in the background.
    StopJobs(String),
    /// Ask the Claude Agent process of this session, if it has one, what its context holds.
    AskContext(String),
    /// Stop the subagent, or the command in the background, that the tool call `call` of the session's
    /// Claude Agent process started; the turn and every other task go on. Of an Antigravity or Grok Build
    /// process, between turns: the commands it left running, all of them.
    StopTask {
        /// The session.
        session: String,
        /// The id of the call that started the task.
        call: String,
    },
    /// Read a session's messages.
    LoadSession(String),
    /// Write a session to disk.
    SaveSession(Box<Session>),
    /// Have the writer let go of what it keeps of a session's files, and with that of its hold on
    /// the session's replies: for a session whose messages the shell no longer holds.
    ForgetSession(String),
    /// Delete a session's files.
    DeleteSession(String),
    /// Write an agent to disk.
    SaveAgent(Box<Agent>),
    /// Delete an agent's file.
    DeleteAgent(String),
    /// Remove what an agent noted (`core::notes`).
    ForgetNotes {
        /// The agent's id.
        agent: String,
        /// The folder of the project whose notes go; `None` for everything the agent noted.
        project: Option<String>,
    },
    /// Write the settings (the shell's) to disk.
    SaveConfig,
    /// Fetch a connection's model list.
    LoadModels(Box<Connection>),
    /// Ask Claude Code what a Claude account offers.
    ProbeClaude(Box<Connection>),
    /// Ask Claude Code which MCP servers (claude.ai connectors among them) a Claude account's sessions get.
    ProbeConnectors(Box<Connection>),
    /// Ask Claude Code where a Claude account's plan limits stand (its own `/usage`).
    CheckLimits(Box<Connection>),
    /// Ask an API provider what its account has left to spend (`shell/balance.rs`).
    CheckBalance(Box<Connection>),
    /// Open Claude Code's own sign-in for a Claude account, in a terminal.
    ClaudeLogin(Box<Connection>),
    /// Ask Codex what a Codex account offers.
    ProbeCodex(Box<Connection>),
    /// Open Codex's own sign-in for a Codex account, in a terminal.
    CodexLogin(Box<Connection>),
    /// Say what an Antigravity or Grok Build account offers: what is kept of it, or `fresh`, by asking the
    /// agent (Grok is always asked: it answers at once).
    ProbeAcp {
        /// The account.
        connection: Box<Connection>,
        /// Whether to ask the agent (start Antigravity), whatever is kept.
        fresh: bool,
    },
    /// Open the agent's own sign-in for an Antigravity or Grok Build account, in a terminal.
    AcpLogin(Box<Connection>),
    /// Open the maker's own installer of Claude Code, Codex, Antigravity or Grok Build, in a terminal.
    Install(Cli),
    /// Have Claude Code, Codex or Grok Build update itself, with its own command, in a terminal.
    UpdateTool(Cli),
    /// Look on disk for Claude Code, Codex, Antigravity and Grok Build.
    FindTools,
    /// Search every session's messages.
    Search {
        /// The text to find.
        query: String,
        /// Counts searches, to drop a late answer.
        generation: u64,
    },
    /// Read the usage log, for the statistics.
    LoadStats,
    /// Add a response's usage to the log.
    LogUsage(Box<Record>),
    /// Keep the accounts' plan limits for the next start.
    SaveLimits(HashMap<String, Limits>),
    /// Keep what models the accounts offer for the next start.
    SaveModels(KnownModels),
    /// Have git do something in a folder.
    Git {
        /// The folder.
        folder: String,
        /// What to do there.
        job: git::Job,
    },
    /// Change the skill library, or read a repository of skills.
    Skills(skills::Job),
    /// Look after the sessions' worktrees: clean up, take one away, measure.
    Worktree(worktree::Job),
    /// List a folder's files, for naming one in a message.
    ListFiles(String),
    /// List what is right inside a folder, for naming something outside the session's folder in a message.
    ListEntries(String),
    /// Ask for a folder.
    PickFolder,
    /// Ask for an image file.
    PickPicture,
    /// Ask for files to send along with a message.
    PickFiles,
    /// Take what the clipboard holds that is not text (copied files, a picture) to send along.
    PasteFiles,
    /// Start a voice call.
    StartCall {
        /// The provider, key and voice.
        config: Box<VoiceConfig>,
        /// Devices and thresholds.
        options: Box<CallOptions>,
    },
    /// Hang up.
    EndCall,
    /// More of the agent's reply, to be spoken.
    Say(String),
    /// The agent's reply is complete.
    FinishReply,
    /// Drop whatever is being or about to be spoken.
    StopSpeaking,
    /// Mute or unmute the microphone.
    Mute(bool),
    /// Something to do with speaking to the app: listen, download a model, put the words somewhere.
    Speech(Speak),
    /// Switch and persist the colour scheme.
    SetTheme(Scheme),
    /// Show the data folder in the file manager.
    OpenDataDir,
    /// Open a link from a reply in the browser.
    OpenLink(String),
    /// Open a file or folder on this computer that a reply links to (`platform::open_file`).
    OpenFile(PathBuf),
    /// Look for a newer version, or download one: only ever because the user clicked.
    Update(update::Job),
    /// Move the downloaded version in and restart into it.
    InstallUpdate(update::Staged),
    /// Put text on the clipboard.
    Copy(String),
    /// Something happened that the user may need telling of while they look elsewhere: a
    /// notification from the system and a flash of the window, as the settings say.
    Notify(Notice),
}

/// Failure to start the app.
#[derive(Debug)]
pub enum StartupError {
    /// The OS refused to create a window.
    Window(winit::error::OsError),
    /// GPU initialisation failed.
    Gpu(GpuError),
}

impl fmt::Display for StartupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Window(e) => write!(f, "cannot create the window: {e}"),
            Self::Gpu(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for StartupError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Window(e) => Some(e),
            Self::Gpu(e) => Some(e),
        }
    }
}

/// The running application.
pub struct App {
    window: Arc<Window>,
    /// For creating the renderer again after the GPU was lost.
    display: winit::event_loop::OwnedDisplayHandle,
    /// `None` between a lost GPU's renderer and its successor: the old one
    /// lets go of the window before the new one takes it.
    renderer: Option<Renderer>,
    /// When to try again to bring back a lost GPU.
    gpu_retry: Option<Instant>,
    /// When to draw again: after a frame that could not be shown, or the next frame of a working agent's face.
    redraw_at: Option<Instant>,
    /// What could be seen of the window when it was last looked at, without the keyboard ([`sight::look`]).
    sight: Option<(Instant, Sight)>,
    /// Other windows cover the window, so the last frame asked for was not drawn.
    covered: bool,
    /// When to look again whether a covered window still is.
    look_at: Option<Instant>,
    /// A frame was put off until then: nothing on screen is due sooner.
    hold: Option<Instant>,
    /// The last frame looked as the one before it, so the window was left as it was.
    same: bool,
    /// The refresh rate of the window's screen in millihertz, when the platform says.
    refresh: Option<u32>,
    fonts: Fonts,
    atlas: GlyphAtlas,
    images: ImageAtlas,
    instances: Vec<Instance>,
    proxy: EventLoopProxy<WorkerEvent>,
    clipboard: Option<Clipboard>,
    ui: Ui,
    start: Instant,
    last_frame: Instant,
    shell: Shell,
    /// Where sessions are saved; `None` when there is no home directory.
    sessions_dir: Option<PathBuf>,
    /// Where agents are saved; `None` without a home directory.
    agents: Option<Records>,
    /// Performs every file write, in order, off the UI thread.
    writer: Writer,
    /// The agent's process (Claude Code, Codex, Antigravity, Grok Build) of each session that has one.
    live: HashMap<String, Live>,
    /// The running API turn of each session that has one.
    turns: HashMap<String, Control>,
    /// The hold on the worktree of each session something works in (a
    /// turn, an agent's process): nothing cleans it up meanwhile.
    leases: HashMap<String, worktree::Lease>,
    /// The sessions whose message waits for its worktree to be ready.
    preparing: HashSet<String>,
    /// The message of each session that waits for its Claude Code to take another model or effort.
    retuning: HashMap<String, Box<Pending>>,
    /// The engine (a Claude process, an API turn) each session hears from,
    /// by a number given to each: what one it replaced still says is dropped.
    generations: HashMap<String, u64>,
    /// The number the next engine gets.
    next_generation: u64,
    /// Tools approved for the rest of each API session.
    approved: HashMap<String, Arc<Mutex<HashSet<String>>>>,
    /// The skills each API session has had since its first turn here: its
    /// tool list stays as it began.
    skill_sets: HashMap<String, Arc<Vec<Skill>>>,
    /// The commands each API session's agent runs in the background: they
    /// outlive its turns, and stop with the session, `/clear` or the app.
    jobs: HashMap<String, Arc<Jobs>>,
    /// The user's MCP servers, connected for API sessions, and the settings they were made from.
    mcp: Option<(Vec<McpServer>, McpHub)>,
    /// The voice call in progress.
    call: Option<Call>,
    /// What listens when the user dictates, once they have a model for it.
    voice: Voice,
    /// What shows over the other programs while they dictate into one.
    pill: Floating,
    /// When that is drawn next.
    pill_at: Option<Instant>,
    /// Esc is taken from the other programs: a dictation into one of them goes on.
    escape_taken: bool,
    /// Whoever watches the keys was told that the user dictates.
    dictating: bool,
    /// The other programs' sound is lowered because the user speaks; `true`: and paused where it can be.
    quiet: Option<bool>,
    scheme: Scheme,
    /// Colours drawn this frame; differs from `scheme` during a cross-fade.
    palette: Palette,
    /// Palette a cross-fade started from, and its progress in `0..=1`.
    fade: Option<(Palette, f32)>,
    /// Whether the window has been made visible (after the first frame).
    shown: bool,
    /// Cursor currently set on the window.
    cursor: CursorIcon,
    /// Input-method candidate area last sent to the window.
    ime_area: Option<Rect>,
    /// Interface zoom in percent, on top of the display's scale.
    zoom: u16,
    /// The title bar's close button was clicked: the window closes as the
    /// settings say ([`CloseAction`]) once the frame is drawn.
    closing: bool,
    /// The tray icon that brings the window back (Windows only).
    tray: Option<Tray>,
    /// The window is hidden, its icon in the tray.
    hidden: bool,
    /// What a click on a notification that is still out opens.
    notice_for: Leads,
    /// When the newest notification was handed to the system.
    notice_at: Option<Instant>,
    /// What keeps the computer from sleeping while agents work, if the settings ask for it.
    awake: platform::Awake,
    /// The platform says the window cannot be seen (minimised, hidden or covered), where it says.
    occluded: bool,
    /// When the title bar strip was last pressed, to maximize on a second press.
    title_press: Option<f32>,
    /// The new version to start once the app has closed: an update was moved in.
    restart: Option<PathBuf>,
}

impl App {
    /// Creates the window and GPU state and reads what was saved.
    ///
    /// # Errors
    /// See [`StartupError`].
    pub fn new(event_loop: &ActiveEventLoop, proxy: EventLoopProxy<WorkerEvent>) -> Result<Self, StartupError> {
        let config = Config::load().unwrap_or_else(|e| {
            log::error(format!("ignoring unreadable settings: {e}"));
            Config::default()
        });
        let scheme = Scheme::from_key(config.theme.as_deref());
        let zoom = config.zoom.as_deref().and_then(|z| z.parse().ok()).map_or(100, |z: u16| z.clamp(ZOOM.0, ZOOM.1));
        let ((width, height), maximized) = window_state(config.window.as_deref());
        let attributes = Window::default_attributes()
            .with_title("AtroxaBot")
            .with_inner_size(LogicalSize::new(width, height))
            .with_min_inner_size(min_size(zoom, event_loop.primary_monitor()))
            // Windows shows a window as it maximizes it, so there it waits
            // for the first frame (see `frame`).
            .with_maximized(maximized && !cfg!(windows))
            .with_theme(Some(window_theme(scheme)))
            // Shown after the first frame so the user never sees a blank window.
            .with_visible(false)
            // The app draws its own title bar (`titlebar.rs`), in the scheme's colours.
            .with_decorations(!titlebar::CUSTOM);
        // Undecorated, a window still casts the system's shadow.
        #[cfg(windows)]
        let attributes =
            winit::platform::windows::WindowAttributesExtWindows::with_undecorated_shadow(attributes, true);
        // Let the sidebar run under a transparent title bar on macOS.
        #[cfg(target_os = "macos")]
        let attributes = {
            use winit::platform::macos::WindowAttributesExtMacOS;
            attributes.with_titlebar_transparent(true).with_fullsize_content_view(true).with_title_hidden(true)
        };
        // Wayland's app id and X11's WM_CLASS: desktops match it to the
        // installed `atroxabot.desktop` for the name and icon.
        #[cfg(target_os = "linux")]
        let attributes =
            winit::platform::wayland::WindowAttributesExtWayland::with_name(attributes, "atroxabot", "atroxabot");
        let window = Arc::new(event_loop.create_window(attributes).map_err(StartupError::Window)?);
        set_icon(&window);
        // Chinese, Japanese and Korean input methods deliver text through IME events.
        window.set_ime_allowed(true);
        let sessions_dir = SessionStore::open()
            .inspect_err(|e| log::error(format!("sessions will not be saved: {e}")))
            .ok()
            .map(|store| store.dir().to_owned());
        let reporter = proxy.clone();
        let mut writer = Writer::start(sessions_dir.clone(), move |text: String| {
            let _ = reporter.send_event(WorkerEvent::Problem(text));
        });
        // Most of the start is the GPU's driver: the sessions are read meanwhile.
        let listed = writer.list_sessions();
        let display = event_loop.owned_display_handle();
        let renderer = block_on(Renderer::new(Arc::clone(&window), display.clone())).map_err(StartupError::Gpu)?;

        let images = ImageAtlas::new(renderer.most_side());

        let agents = Records::agents().inspect_err(|e| log::error(format!("agents will not be saved: {e}"))).ok();
        // Agents are a handful of small files: read here, before the first frame.
        let (saved, unreadable) = match agents.as_ref().map(Records::list::<Agent>) {
            Some(Ok((agents, errors))) => (agents, errors.len()),
            Some(Err(e)) => {
                log::error(format!("cannot list the agents: {e}"));
                (Vec::new(), 1)
            }
            None => (Vec::new(), 0),
        };
        let (sessions, lost) = listed.recv().unwrap_or_default();
        let mut shell = Shell::new(config, saved.into_iter().filter(|agent| !agent.is_newer()).collect(), sessions);
        shell.unlisted = lost > 0;
        shell.cores = cores::count();
        if unreadable + lost > 0 {
            shell.notify(
                "Some saved agents or sessions could not be read and are not listed. Their files are left untouched."
                    .into(),
            );
        }
        // Started now, not when first needed: another start of the app finds
        // this one by the tray's window.
        let tray_proxy = proxy.clone();
        let tray = Tray::start(move |event| {
            let _ = tray_proxy.send_event(WorkerEvent::Tray(event));
        })
        .inspect_err(|e| {
            if cfg!(windows) {
                log::error(format!("there will be no tray icon: {e}"));
            }
        })
        .ok();
        let now = Instant::now();
        let refresh = refresh_rate(&window);
        let mut app = Self {
            window,
            display,
            renderer: Some(renderer),
            gpu_retry: None,
            redraw_at: None,
            sight: None,
            covered: false,
            look_at: None,
            hold: None,
            same: false,
            refresh,
            fonts: Fonts::load(),
            atlas: GlyphAtlas::default(),
            images,
            instances: Vec::new(),
            voice: Voice::new(proxy.clone()),
            pill: Floating::default(),
            pill_at: None,
            escape_taken: false,
            dictating: false,
            quiet: None,
            proxy,
            clipboard: None,
            ui: Ui::default(),
            start: now,
            last_frame: now,
            shell,
            sessions_dir,
            agents,
            writer,
            live: HashMap::new(),
            turns: HashMap::new(),
            leases: HashMap::new(),
            preparing: HashSet::new(),
            retuning: HashMap::new(),
            generations: HashMap::new(),
            next_generation: 1,
            approved: HashMap::new(),
            skill_sets: HashMap::new(),
            jobs: HashMap::new(),
            mcp: None,
            call: None,
            scheme,
            palette: *scheme.palette(),
            fade: None,
            // A test runs the app without showing it.
            shown: cfg!(test),
            cursor: CursorIcon::Default,
            ime_area: None,
            zoom,
            closing: false,
            tray,
            hidden: false,
            notice_for: Leads::default(),
            notice_at: None,
            awake: platform::Awake::default(),
            occluded: false,
            title_press: None,
            restart: None,
        };
        app.ui.focused = true;
        app.shell.set_icons(provider_icons());
        app.shell.set_limits(stats::load_limits());
        app.shell.set_models(atroxabot_core::load_models());
        // What the sessions used so far starts the usage log, once.
        app.writer.send(Job::StartUsageLog);
        let mut actions = Vec::new();
        app.shell.start(&mut actions);
        app.apply(actions);
        // Nothing of it starts unless the user has a model to speak to.
        app.follow_voice(false);
        app.spawn(|| WorkerEvent::Motion(platform::reduce_motion()));
        // Draw the first frame directly: hidden windows never receive
        // `RedrawRequested` on Windows, so waiting for one would keep the
        // window invisible forever. `frame` shows it once drawn.
        app.frame();
        Ok(app)
    }

    /// Starts a cross-fade to `scheme` and persists it.
    fn set_scheme(&mut self, scheme: Scheme) {
        self.fade = Some((self.palette, 0.0));
        self.scheme = scheme;
        self.window.set_theme(Some(window_theme(scheme)));
        self.shell.config.theme = Some(scheme.key().to_owned());
        self.save_config();
    }

    /// Physical pixels per logical pixel: the display's scale, zoomed.
    fn scale(&self) -> f32 {
        self.window.scale_factor() as f32 * f32::from(self.zoom) / 100.0
    }

    /// The window's area in logical pixels.
    fn view(&self) -> Rect {
        let (scale, size) = (self.scale(), self.window.inner_size());
        Rect::new(0.0, 0.0, size.width as f32 / scale, size.height as f32 / scale)
    }

    fn save_config(&mut self) {
        self.writer.send(Job::SaveConfig(Box::new(self.shell.config.clone())));
        self.follow_voice(false);
    }

    /// Has what listens go by the settings as they are now; `anew` also when only the models on disk changed.
    fn follow_voice(&mut self, anew: bool) {
        self.voice.follow(&self.shell.config, anew);
        self.shell.speech_trouble(self.voice.trouble());
    }

    /// Has Esc and the pill follow what is dictated: Esc is the app's for as long as a dictation into
    /// another program goes on, and the pill shows there. Looked at before every wait of the event loop,
    /// whatever changed it (a key, a click in the window, the engine): one that is over never keeps Esc
    /// from the other programs, and none is left without its way out. It costs next to nothing
    /// while nobody speaks.
    fn follow_speech(&mut self) {
        let taken = self.shell.dictating_elsewhere();
        if std::mem::replace(&mut self.escape_taken, taken) != taken {
            self.voice.take_escape(taken);
        }
        let dictating = self.shell.dictating();
        if std::mem::replace(&mut self.dictating, dictating) != dictating {
            self.voice.dictating(dictating);
        }
        let quiet = self.shell.quiets();
        if std::mem::replace(&mut self.quiet, quiet) != quiet {
            self.voice.quiet(quiet);
        }
        // One that is on its way is drawn at its own pace.
        if self.pill_at.is_none() {
            self.float();
        }
    }

    /// Draws the pill over the other programs as it is now, if there is one.
    fn float(&mut self) {
        let wanted = self.shell.pill();
        if wanted.is_none() && !self.pill.is_up() {
            self.pill_at = None;
            return;
        }
        let tools = Tools {
            fonts: &self.fonts,
            atlases: (&mut self.atlas, &mut self.images),
            palette: &self.palette,
            renderer: self.renderer.as_mut(),
            zoom: f32::from(self.zoom) / 100.0,
            still: self.ui.still,
            below: self.shell.config.speech.below,
        };
        let voice = &self.voice;
        self.pill_at = self.pill.step(wanted, tools, |picture| voice.show(picture));
    }

    /// Runs `job` on a worker thread and posts its result to the event loop.
    fn spawn(&self, job: impl FnOnce() -> WorkerEvent + Send + 'static) {
        let proxy = self.proxy.clone();
        let spawned = std::thread::Builder::new().name("atroxabot-worker".into()).spawn(move || {
            // Fails only if the event loop is gone, i.e. the app is exiting.
            let _ = proxy.send_event(job());
        });
        if let Err(e) = spawned {
            log::error(format!("cannot spawn worker thread: {e}"));
        }
    }

    /// Something to post a session's engine events to the event loop with.
    fn emitter(&self, session: &str) -> impl FnMut(AgentEvent) + Send + 'static {
        let (proxy, session) = (self.proxy.clone(), session.to_owned());
        let generation = self.generations.get(&session).copied().unwrap_or_default();
        move |event| {
            let _ = proxy.send_event(WorkerEvent::Agent { session: session.clone(), generation, event });
        }
    }

    /// A new engine answers `session` from now on: the one it replaces (a
    /// process being closed, say) is no longer heard, so that its last words
    /// cannot end or close the new one.
    fn renew(&mut self, session: &str) {
        self.generations.insert(session.to_owned(), self.next_generation);
        self.next_generation += 1;
    }

    /// Routes a window event.
    pub fn window_event(&mut self, event_loop: &ActiveEventLoop, event: WindowEvent) {
        let scale = self.scale();
        let mut actions = Vec::new();
        match event {
            WindowEvent::CloseRequested => self.close(event_loop),
            WindowEvent::RedrawRequested => {
                self.frame();
                if std::mem::take(&mut self.closing) {
                    self.close(event_loop);
                }
                return;
            }
            WindowEvent::Resized(size) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(size.width, size.height);
                }
                self.refresh = refresh_rate(&self.window);
                self.window.request_redraw();
            }
            // Uncovered, it is drawn again at once (below).
            WindowEvent::Occluded(occluded) => {
                self.occluded = occluded;
                self.forget_frame();
            }
            // Onto another screen, which may refresh at another rate.
            WindowEvent::Moved(_) => {
                self.refresh = refresh_rate(&self.window);
                return;
            }
            WindowEvent::Focused(focused) => {
                // Coming back, perhaps from signing in to Claude in a terminal.
                if focused && !self.ui.focused {
                    self.shell.focused(&mut actions);
                    // The system's motion setting may have changed meanwhile.
                    self.spawn(|| WorkerEvent::Motion(platform::reduce_motion()));
                    // Whatever a notification said is on screen now.
                    self.end_notice();
                }
                if !focused {
                    self.shell.lost_the_keyboard();
                }
                self.ui.focused = focused;
                // What was seen of it without the keyboard says nothing of now.
                self.sight = None;
            }
            // A file dragged onto the window goes along with the next message.
            WindowEvent::DroppedFile(path) => self.spawn(move || WorkerEvent::FilesPicked(attachable(vec![path]))),
            WindowEvent::ModifiersChanged(mods) => self.ui.mods = mods.state(),
            WindowEvent::CursorMoved { position, .. } => {
                self.ui.mouse = (position.x as f32 / scale, position.y as f32 / scale);
                // The mouse is over it: it is seen, and drawn as often as when it has the keyboard.
                if !self.ui.focused {
                    self.sight = Some((Instant::now(), Sight::Pointed));
                }
            }
            WindowEvent::CursorLeft { .. } => {
                self.ui.mouse = (f32::MIN, f32::MIN);
                self.sight = None;
            }
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => {
                if state == ElementState::Pressed {
                    let now = self.start.elapsed().as_secs_f32();
                    // The title bar and the window's edges take the press
                    // themselves; the page never sees it.
                    match titlebar::grab(self.view(), self.ui.mouse, self.window.is_maximized()) {
                        Some(Grab::Resize(direction)) => {
                            let _ = self.window.drag_resize_window(direction);
                        }
                        Some(Grab::Move) if self.title_press.is_some_and(|at| now - at < 0.4) => {
                            self.title_press = None;
                            self.window.set_maximized(!self.window.is_maximized());
                        }
                        Some(Grab::Move) => {
                            self.title_press = Some(now);
                            let _ = self.window.drag_window();
                        }
                        None => self.ui.press(now),
                    }
                } else {
                    self.ui.down = false;
                    self.ui.released = true;
                }
            }
            // The mouse's side buttons go back and forward through the sessions looked at.
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: button @ (MouseButton::Back | MouseButton::Forward),
                ..
            } => self.shell.travel(button == MouseButton::Back, &mut actions),
            WindowEvent::MouseWheel { delta, .. } => {
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (x * 100.0, y * 100.0),
                    MouseScrollDelta::PixelDelta(p) => (p.x as f32 / scale, p.y as f32 / scale),
                };
                // Shift turns a plain wheel sideways, as everywhere else.
                let (dx, dy) = if self.ui.mods.shift_key() && dx == 0.0 { (dy, 0.0) } else { (dx, dy) };
                self.ui.scroll -= dy;
                self.ui.scroll_x -= dx;
            }
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. } if event.state == ElementState::Pressed => {
                let primary =
                    if cfg!(target_os = "macos") { self.ui.mods.super_key() } else { self.ui.mods.control_key() };
                // Quitting when closing does not: Cmd+Q is the macOS menu's own.
                if primary && !cfg!(target_os = "macos") && is_key(&event.logical_key, "q") {
                    event_loop.exit();
                    return;
                }
                if primary && let Some(zoom) = zoomed(self.zoom, &event.logical_key) {
                    if zoom != self.zoom {
                        self.zoom = zoom;
                        // The smallest window holds the same layout at any zoom.
                        self.window.set_min_inner_size(Some(min_size(zoom, self.window.current_monitor())));
                        // Resent next frame at the new zoom.
                        self.ime_area = None;
                        self.shell.config.zoom = (zoom != 100).then(|| zoom.to_string());
                        self.save_config();
                    }
                    self.window.request_redraw();
                    return;
                }
                self.shell.key(&event, self.ui.mods, &mut self.clipboard, &mut actions);
                self.ui.last_edit = self.ui.time;
            }
            WindowEvent::Ime(ime) => {
                match ime {
                    Ime::Commit(text) => self.shell.ime_commit(&text, &mut actions),
                    Ime::Preedit(text, cursor) => self.shell.ime_preedit(text, cursor),
                    Ime::Disabled => self.shell.ime_preedit(String::new(), None),
                    Ime::Enabled => return,
                }
                self.ui.last_edit = self.ui.time;
            }
            _ => return,
        }
        self.apply(actions);
        self.window.request_redraw();
    }

    /// Closes the window as the settings say: into the tray (or behind the
    /// Dock icon), minimised, or by quitting.
    fn close(&mut self, event_loop: &ActiveEventLoop) {
        match CloseAction::from_key(self.shell.config.close.as_deref()) {
            CloseAction::Quit => event_loop.exit(),
            CloseAction::Minimize => self.window.set_minimized(true),
            CloseAction::Background => self.go_to_background(event_loop),
        }
    }

    /// Takes the window off the screen while the app keeps running.
    #[cfg_attr(target_os = "macos", allow(clippy::unused_self, reason = "macOS hides the whole app"))]
    fn go_to_background(&mut self, event_loop: &ActiveEventLoop) {
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::ActiveEventLoopExtMacOS;
            event_loop.hide_application();
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = event_loop;
            match &self.tray {
                Some(tray) => {
                    tray.show();
                    self.window.set_visible(false);
                    self.hidden = true;
                }
                // Without a tray icon a hidden window could not be found again.
                None => self.window.set_minimized(true),
            }
        }
    }

    /// Brings the window back to the front, from the tray or minimised.
    fn restore(&mut self) {
        if std::mem::take(&mut self.hidden) {
            self.window.set_visible(true);
        }
        self.forget_frame();
        self.end_notice();
        if self.window.is_minimized() == Some(true) {
            self.window.set_minimized(false);
        }
        self.window.focus_window();
        self.window.request_redraw();
    }

    /// The tray icon leaves unless the window is hidden behind it: a notification it was kept
    /// for is answered, or the user is back at the window. Windows takes the notification out
    /// of its list along with the icon.
    fn end_notice(&mut self) {
        (self.notice_for, self.notice_at) = (Leads::Nowhere, None);
        if let Some(tray) = self.tray.as_ref().filter(|_| !self.hidden) {
            tray.hide();
        }
    }

    /// Tells the user what `notice` says, as far as the settings ask: the window's button
    /// flashes while another app has the keyboard, and the system shows a notification while
    /// the window stands as [`When`] says.
    fn tell(&mut self, notice: Notice) {
        let settings = &self.shell.config.notifications;
        let (off, silent, flash) = (settings.off, settings.silent, !settings.no_flash);
        let when = When::from_key(settings.when.as_deref());
        if flash && !self.ui.focused {
            self.window.request_user_attention(Some(UserAttentionType::Informational));
        }
        let standing =
            Standing { focused: self.ui.focused, hidden: self.put_away(), shows: self.shell.shows(&notice.session.1) };
        if !off && when.tells(standing) {
            self.deliver(notice, silent);
        }
    }

    /// Hands `notice` to the system. That it could not be shown is said in the log only: it came while
    /// the user looked elsewhere.
    #[cfg_attr(not(windows), allow(clippy::unused_self, reason = "only Windows keeps what a click leads to"))]
    fn deliver(&mut self, notice: Notice, silent: bool) {
        #[cfg(windows)]
        if let Some(tray) = &self.tray {
            tray.notify(&notice.title, &notice.body(), silent);
            self.notice_for.add(notice.session);
            self.notice_at = Some(Instant::now());
        }
        #[cfg(not(windows))]
        {
            let shown = std::thread::Builder::new().name("atroxabot-notice".into()).spawn(move || {
                if let Err(e) = platform::notify(&notice.title, &notice.about, &notice.text, silent) {
                    log::error(format!("cannot show a notification: {e}"));
                }
            });
            if let Err(e) = shown {
                log::error(format!("cannot spawn the notification's thread: {e}"));
            }
        }
    }

    /// What follows from how things stand now, looked at before the event loop sleeps: the
    /// computer is kept awake while the settings ask for it and an agent works, and what agents run
    /// leaves the cores alone that the settings keep free.
    pub fn settle(&mut self) {
        self.awake.set(self.shell.config.keep_awake && self.shell.is_busy());
        cores::leave_free(self.shell.cores_free());
        self.follow_speech();
    }

    /// The new version to start now that the app closes, if an update was moved in.
    pub fn take_restart(&mut self) -> Option<PathBuf> {
        self.restart.take()
    }

    /// Applies a result from another thread.
    pub fn worker_event(&mut self, event_loop: &ActiveEventLoop, event: WorkerEvent) {
        let mut actions = Vec::new();
        // The pace a frame is asked for at, for what arrives many times a second.
        let mut pace = None;
        // Whether it was something about speaking that the window does not show.
        let mut unseen = false;
        match event {
            WorkerEvent::Tray(TrayEvent::Open) => self.restore(),
            // A click on a notification leads to what it was about.
            WorkerEvent::Tray(TrayEvent::Notice) => {
                // Taken first: bringing the window back ends what is out.
                let about = self.notice_for.take();
                self.restore();
                if let Some((agent, session)) = about {
                    self.shell.open_found(&agent, &session, &mut actions);
                }
            }
            // It left the screen for Windows' list: kept there, with its icon, until the user is back.
            // One that goes as another comes was pushed out by it: the icon it needs stays.
            WorkerEvent::Tray(TrayEvent::NoticeGone) => {
                let replaced = self.notice_at.is_some_and(|at| at.elapsed() < NOTICE_SETTLES);
                if self.ui.focused && !replaced {
                    self.end_notice();
                }
            }
            WorkerEvent::Tray(TrayEvent::Quit) | WorkerEvent::Quit => event_loop.exit(),
            WorkerEvent::Update(report) => self.shell.update_report(report),
            WorkerEvent::Thumbnail(key, pixels) => self.images.insert(key, pixels),
            // From an engine that was replaced: nothing it says matters any more, and nothing is drawn for it.
            WorkerEvent::Agent { session, generation, .. } if self.generations.get(&session) != Some(&generation) => {
                return;
            }
            WorkerEvent::Agent { session, event, .. } => {
                if matches!(event, AgentEvent::TurnEnded { .. }) {
                    self.turns.remove(&session);
                    // A turn through an API is all that worked in its worktree; a process stays in it.
                    if !self.live.contains_key(&session) {
                        self.leases.remove(&session);
                    }
                }
                // Of a session that is not the one shown, only the sidebar says anything.
                pace = Some(if self.shell.shows(&session) { STREAM_FPS } else { BUSY_FPS });
                self.shell.agent_event(&session, event, &mut actions);
            }
            WorkerEvent::Models { connection, result } => {
                if let Err(e) = &result {
                    log::error(format!("could not list models: {e}"));
                }
                self.shell.models_loaded(&connection, result);
            }
            WorkerEvent::SessionLoaded { session, result } => {
                // The writer is told what the files hold before the shell has the session: whatever
                // save the shell then asks for is queued after it, and adds to the files.
                let result = result.map(|found| {
                    let (loaded, kept) = *found;
                    self.writer.send(Job::AdoptSession(session.clone(), kept));
                    loaded
                });
                self.shell.session_loaded(&session, result, &mut actions);
            }
            WorkerEvent::Call(event) => {
                if matches!(event, CallEvent::Ended(_)) {
                    self.hang_up();
                }
                self.shell.call_event(event, &mut actions);
            }
            WorkerEvent::Speech(event) => {
                // How loud it is moves what is drawn while they speak anyway; words only show in the window
                // when they are for it.
                let level = matches!(event, SpeechEvent::Dictation(DictationEvent::Level(_)));
                let words = matches!(event, SpeechEvent::Dictation(DictationEvent::Partial { .. }));
                // What listens is set up for the models that are there: these say that they changed.
                let anew = matches!(
                    event,
                    SpeechEvent::Fetched(_, Fetched::Done) | SpeechEvent::Moved(_) | SpeechEvent::Found(_)
                );
                self.shell.speech_event(event, self.ui.focused, &mut actions);
                if anew {
                    self.follow_voice(true);
                }
                unseen = level || (words && !self.shell.speaking_here());
                pace = Some(STREAM_FPS);
            }
            WorkerEvent::FolderPicked(folder) => self.shell.folder_picked(folder, &mut actions),
            WorkerEvent::PicturePicked(picture) => self.shell.picture_picked(picture),
            WorkerEvent::FilesPicked(files) => self.shell.files_picked(files),
            WorkerEvent::ClaudeInfo { connection, result } => {
                if let Err(e) = &result {
                    log::error(format!("Claude Code could not be asked about an account: {e}"));
                }
                self.shell.claude_info(&connection, result);
                self.shell.keep_models(&connection, &mut actions);
            }
            WorkerEvent::CodexInfo { connection, result } => {
                if let Err(e) = &result {
                    log::error(format!("Codex could not be asked about an account: {e}"));
                }
                self.shell.codex_info(&connection, result, &mut actions);
                self.shell.keep_models(&connection, &mut actions);
            }
            WorkerEvent::AcpInfo { connection, result } => {
                if let Err(e) = &result {
                    log::error(format!("An account of Antigravity or Grok Build could not be asked about: {e}"));
                }
                self.shell.acp_info(&connection, result);
                self.shell.keep_models(&connection, &mut actions);
            }
            WorkerEvent::LimitsChecked { connection, result } => {
                match &result {
                    Err(e) => log::error(format!("An account could not say where its plan's limits stand: {e}")),
                    Ok(PlanCheck::Unavailable) => {
                        log::error("Claude Code could not get a plan's limits from Anthropic");
                    }
                    Ok(_) => {}
                }
                self.shell.limits_checked(&connection, result, &mut actions);
            }
            WorkerEvent::BalanceChecked { connection, result } => {
                if let Err(e) = &result {
                    log::error(format!("a provider could not say what its account has left: {e}"));
                }
                let none = || "The provider sent no balance.".to_owned();
                let result = result.map_err(|e| e.to_string()).and_then(|balance| balance.ok_or_else(none));
                self.shell.balance_checked(&connection, result);
            }
            WorkerEvent::Connectors { connection, result } => {
                if let Err(e) = &result {
                    log::error(format!("Claude Code could not say which MCP servers an account has: {e}"));
                }
                self.shell.connectors_loaded(&connection, result);
            }
            WorkerEvent::SearchResults { generation, hits } => self.shell.search_results(generation, hits),
            WorkerEvent::Looked { session, ask, found } => {
                let verdict = found.map_or_else(Verdict::Refuse, Verdict::Answer);
                self.run(Action::Decide { session, ask, verdict });
            }
            WorkerEvent::Stats(ledger) => self.shell.stats_loaded(*ledger),
            WorkerEvent::Git { folder, report } => self.shell.git_report(&folder, report),
            WorkerEvent::Files { folder, files } => self.shell.files_listed(&folder, files),
            WorkerEvent::Skills(report) => self.shell.skills_report(report),
            WorkerEvent::Worktree(report) => self.shell.worktree_report(report, &mut actions),
            WorkerEvent::Retuned { session, outcome } => self.retuned(&session, &outcome),
            WorkerEvent::WorktreeReady { pending, generation, prepared } => {
                let Pending { agent, connection, model, mut session, text } = *pending;
                let id = session.id.clone();
                // Stopped or deleted meanwhile: the message no longer goes. One sent since then is
                // waiting for a worktree of its own asking, and is not this one's to answer for.
                let wanted = self.generations.get(&id) == Some(&generation) && self.preparing.remove(&id);
                match prepared {
                    Ok(prepared) => {
                        // Made is made: the session keeps it either way, so it is found again and cleaned up.
                        self.shell.worktree_ready(&id, &prepared.worktree, &prepared.workdir, &mut actions);
                        // Not all the local files its repository names were copied into it.
                        if let Some(note) = prepared.note {
                            self.shell.notify(note);
                        }
                        if wanted {
                            session.worktree = Some(prepared.worktree);
                            session.workdir = prepared.workdir;
                            self.leases.insert(id, prepared.lease);
                            self.start_turn(&agent, &connection, model, session, &text);
                        }
                    }
                    Err(problem) if wanted => {
                        fail(self.emitter(&id), format!("Its worktree could not be made ready: {problem}"));
                    }
                    Err(_) => {}
                }
            }
            WorkerEvent::Problem(text) => self.shell.notify(text),
            WorkerEvent::Motion(still) => self.ui.still = still,
            WorkerEvent::Tools(found) => self.shell.tools_found(found, &mut actions),
        }
        self.apply(actions);
        if unseen {
            return;
        }
        match pace {
            Some(fps) => self.frame_within(frame_interval(self.refresh, fps)),
            None => self.window.request_redraw(),
        }
    }

    /// Asks for a frame no sooner than `least` after the last one: what arrives many times a second is
    /// shown at that pace, not drawn at every arrival. A frame drawn for anything else meanwhile shows it too.
    fn frame_within(&mut self, least: Duration) {
        match due(self.last_frame, Instant::now(), least) {
            None => self.window.request_redraw(),
            Some(at) => self.redraw_at = Some(self.redraw_at.map_or(at, |known| known.min(at))),
        }
    }

    fn apply(&mut self, actions: Vec<Action>) {
        for action in actions {
            self.run(action);
        }
    }

    fn run(&mut self, action: Action) {
        match action {
            Action::Send { agent, connection, model, session, text } => {
                self.send(&agent, &connection, model, *session, &text);
            }
            Action::Compact { agent, connection, model, session } => self.compact(&agent, &connection, model, *session),
            Action::StopJobs(session) => self.stop_jobs(&session),
            Action::ForgetApprovals(session) => drop(self.approved.remove(&session)),
            Action::Stop(session) => self.halt(&session, true),
            Action::Interrupt(session) => self.halt(&session, false),
            Action::Abandon(session) => self.abandon(&session),
            Action::Suggest(session) => {
                if let Some(live) = self.live.get(&session) {
                    live.suggest();
                }
            }
            Action::FollowUp { session, message } => {
                if let Some(live) = self.live.get(&session) {
                    live.follow_up(*message);
                } else if let Some(turn) = self.turns.get(&session) {
                    turn.follow_up(*message);
                }
            }
            Action::TakeBack { session, id } => {
                let mut emit = self.emitter(&session);
                let asked = if let Some(Live::Claude(live)) = self.live.get(&session) {
                    let (mut emit, id) = (self.emitter(&session), id.clone());
                    live.take_back(&id.clone(), move |back| emit(AgentEvent::Returned { id, back })).is_ok()
                } else {
                    false
                };
                if !asked {
                    let back = self.turns.get(&session).is_some_and(|turn| turn.take_back(&id));
                    emit(AgentEvent::Returned { id, back });
                }
            }
            Action::Decide { session, ask, verdict } => {
                if let Some(turn) = self.turns.get(&session) {
                    turn.decide(&ask, verdict);
                } else if let Some(live) = self.live.get(&session) {
                    live.decide(&ask, verdict);
                }
            }
            Action::Look { session, ask, look } => {
                let store = self.sessions_dir.clone().map(SessionStore::at);
                // After what was saved so far is written, as a session is opened.
                let (written, wait) = mpsc::channel();
                self.writer.send(Job::Written(written));
                self.spawn(move || {
                    let _ = wait.recv();
                    let found = store.ok_or_else(|| "the sessions cannot be read".to_owned());
                    WorkerEvent::Looked { session, ask, found: found.and_then(|store| look.run(&store)) }
                });
            }
            Action::CloseLive(session) => {
                if let Some(live) = self.live.remove(&session) {
                    // Its worktree is let go once the process has ended.
                    retire(live, self.leases.remove(&session));
                }
            }
            Action::AskContext(session) => {
                if let Some(live) = self.live.get(&session) {
                    live.ask_context();
                }
            }
            Action::StopTask { session, call } => match self.live.get(&session) {
                Some(Live::Claude(agent)) => {
                    if !agent.stop_task(&call) {
                        log::error(format!("session {session}: Claude Code named no task for the call {call}"));
                    }
                }
                // Between turns the stop of Antigravity or Grok ends the commands it left running, all of
                // them: it has none for one alone. The one asked about is taken off the list here; the
                // others as the agent says their end.
                Some(Live::Acp(agent)) => {
                    agent.interrupt();
                    self.emitter(&session)(AgentEvent::Background { id: call, what: String::new(), ended: true });
                }
                Some(Live::Codex(_)) | None => {}
            },
            Action::LoadSession(session) => {
                if let Some(store) = self.sessions_dir.clone().map(SessionStore::at) {
                    // Read once the writes queued so far are done: a session that was just let go of
                    // (`shell/warm.rs`) may have its last save still waiting, and would be read without it.
                    let (written, wait) = mpsc::channel();
                    self.writer.send(Job::Written(written));
                    self.spawn(move || {
                        // An error is the writer gone, with the app.
                        let _ = wait.recv();
                        WorkerEvent::SessionLoaded { result: store.load_kept(&session).map(Box::new), session }
                    });
                }
            }
            Action::SaveSession(session) => self.writer.send(Job::SaveSession(session)),
            Action::ForgetSession(session) => self.writer.send(Job::ForgetSession(session)),
            Action::DeleteSession(session) => {
                self.preparing.remove(&session);
                self.retuning.remove(&session);
                self.approved.remove(&session);
                self.skill_sets.remove(&session);
                self.stop_jobs(&session);
                // No engine answers it again. A turn that was only told to stop still has its end to say,
                // which lets go of it and of its worktree: that one is heard out.
                if !self.turns.contains_key(&session) {
                    self.generations.remove(&session);
                }
                self.writer.send(Job::DeleteSession(session));
            }
            Action::SaveAgent(agent) => {
                if let Some(agents) = &self.agents {
                    self.writer.send(Job::SaveAgent(agents.clone(), agent));
                }
            }
            Action::DeleteAgent(agent) => {
                if let Some(agents) = &self.agents {
                    self.writer.send(Job::DeleteAgent(agents.clone(), agent));
                }
            }
            Action::ForgetNotes { agent, project } => {
                if let Some(dir) = notes::dir_of(&agent) {
                    self.writer.send(Job::ForgetNotes(dir, project));
                }
            }
            Action::SaveConfig => self.save_config(),
            Action::LoadModels(connection) => self.spawn(move || {
                let client = client_for(&connection);
                WorkerEvent::Models { connection: connection.id.clone(), result: client.models() }
            }),
            Action::ProbeClaude(connection) => self.spawn(move || WorkerEvent::ClaudeInfo {
                result: atroxabot_core::claude_info(&connection),
                connection: connection.id.clone(),
            }),
            Action::ProbeConnectors(connection) => self.spawn(move || WorkerEvent::Connectors {
                result: atroxabot_core::claude_connectors(&connection),
                connection: connection.id.clone(),
            }),
            Action::CheckLimits(connection) => self.spawn(move || WorkerEvent::LimitsChecked {
                result: atroxabot_core::plan_usage(&connection, platform::from_local),
                connection: connection.id.clone(),
            }),
            Action::CheckBalance(connection) => self.spawn(move || WorkerEvent::BalanceChecked {
                result: client_for(&connection).balance(),
                connection: connection.id.clone(),
            }),
            Action::ClaudeLogin(connection) => {
                self.sign_in("Sign in to Claude", atroxabot_core::claude_login(&connection), "Claude Code");
            }
            Action::ProbeCodex(connection) => self.spawn(move || WorkerEvent::CodexInfo {
                result: atroxabot_core::codex_info(&connection),
                connection: connection.id.clone(),
            }),
            Action::CodexLogin(connection) => {
                self.sign_in("Sign in to Codex", atroxabot_core::codex_login(&connection), "Codex");
            }
            Action::ProbeAcp { connection, fresh } => self.spawn(move || WorkerEvent::AcpInfo {
                result: atroxabot_core::acp_info(&connection, fresh),
                connection: connection.id.clone(),
            }),
            Action::AcpLogin(connection) => {
                // The agent's own sign-in, in a terminal the user sees: the app only starts it.
                match atroxabot_core::acp_login(&connection) {
                    Some(login) => {
                        let title = format!("Sign in to {}", connection.kind.label());
                        if let Err(e) = in_terminal(&title, &login) {
                            self.shell.notify(format!("The sign-in could not be opened: {e}"));
                        }
                    }
                    // Its row says so, and offers the installer.
                    None => self.shell.acp_info(&connection.id, Err(AcpError::NotFound)),
                }
            }
            Action::Install(cli) => {
                // The maker's own installer, in a terminal the user sees and answers: the app only starts it.
                let (title, installer) = match cli {
                    Cli::Claude => ("Install Claude Code", atroxabot_core::claude_install()),
                    Cli::Codex => ("Install Codex", atroxabot_core::codex_install()),
                    Cli::Antigravity => ("Install Antigravity", atroxabot_core::antigravity_install()),
                    Cli::Grok => ("Install Grok Build", atroxabot_core::grok_install()),
                };
                match in_terminal(title, &installer) {
                    Ok(()) => self.shell.installing(cli),
                    Err(e) => self.shell.notify(format!("The installer could not be opened: {e}")),
                }
            }
            Action::UpdateTool(cli) => {
                // The tool's own command, in a terminal the user sees: the app only starts it.
                let updater = match cli {
                    Cli::Claude => atroxabot_core::claude_update().map(|update| ("Update Claude Code", update)),
                    Cli::Codex => atroxabot_core::codex_update().map(|update| ("Update Codex", update)),
                    Cli::Antigravity => {
                        atroxabot_core::antigravity_update().map(|update| ("Update Antigravity", update))
                    }
                    Cli::Grok => atroxabot_core::grok_update().map(|update| ("Update Grok Build", update)),
                };
                match updater.map(|(title, update)| in_terminal(title, &update)) {
                    Some(Ok(())) => self.shell.updating(cli),
                    Some(Err(e)) => self.shell.notify(format!("The update could not be opened: {e}")),
                    None => {}
                }
            }
            Action::FindTools => self.spawn(|| {
                WorkerEvent::Tools([
                    (Cli::Claude, atroxabot_core::find_claude().is_some()),
                    (Cli::Codex, atroxabot_core::find_codex().is_some()),
                    (Cli::Antigravity, atroxabot_core::find_antigravity().is_some()),
                    (Cli::Grok, atroxabot_core::find_grok().is_some()),
                ])
            }),
            Action::Search { query, generation } => {
                if let Some(store) = self.sessions_dir.clone().map(SessionStore::at) {
                    self.spawn(move || WorkerEvent::SearchResults {
                        generation,
                        hits: store.search(&query, 30).unwrap_or_default(),
                    });
                }
            }
            Action::LoadStats => {
                let store = self.sessions_dir.clone().map(SessionStore::at);
                self.spawn(move || {
                    // The log; before there is one, what the sessions still say.
                    let logged = Ledger::path().ok().and_then(|path| Ledger::read(&path));
                    let sessions = || store.map(|store| Ledger::collect(&store.all())).unwrap_or_default();
                    WorkerEvent::Stats(Box::new(logged.unwrap_or_else(sessions)))
                });
            }
            Action::LogUsage(record) => self.writer.send(Job::LogUsage(record)),
            Action::SaveLimits(limits) => self.writer.send(Job::SaveLimits(limits)),
            Action::SaveModels(models) => self.writer.send(Job::SaveModels(models)),
            Action::Git { folder, job } => {
                self.spawn(move || WorkerEvent::Git { report: git::run(std::path::Path::new(&folder), job), folder });
            }
            Action::Skills(job) => self.spawn(move || WorkerEvent::Skills(skills::run(job))),
            Action::Worktree(job) => self.spawn(move || WorkerEvent::Worktree(worktree::run(job))),
            Action::ListFiles(folder) => {
                self.spawn(move || WorkerEvent::Files { files: git::files(std::path::Path::new(&folder)), folder });
            }
            Action::ListEntries(folder) => {
                self.spawn(move || WorkerEvent::Files { files: git::entries(std::path::Path::new(&folder)), folder });
            }
            Action::PickFolder => {
                self.spawn(|| match platform::pick_folder("Choose the folder this session works in") {
                    Ok(folder) => WorkerEvent::FolderPicked(folder.map(|path| path.display().to_string())),
                    Err(e) => WorkerEvent::Problem(format!("Could not open the folder picker: {e}")),
                });
            }
            Action::PickFiles => self.spawn(|| match platform::pick_any("Choose files to send along") {
                Ok(files) => WorkerEvent::FilesPicked(attachable(files)),
                Err(e) => WorkerEvent::Problem(format!("Could not open the file picker: {e}")),
            }),
            Action::PasteFiles => self.spawn(|| {
                // A pasted picture becomes a file of the app's own.
                let saved = Config::dir().map_err(|e| e.to_string()).and_then(|dir| {
                    let dir = dir.join("attachments");
                    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                    platform::clipboard_files(&dir.join(format!("{}.png", atroxabot_core::new_id())))
                        .map_err(|e| e.to_string())
                });
                match saved {
                    Ok(files) => WorkerEvent::FilesPicked(attachable(files)),
                    Err(e) => WorkerEvent::Problem(format!("Could not read the clipboard: {e}")),
                }
            }),
            Action::PickPicture => self.spawn(|| match platform::pick_image() {
                Ok(picture) => WorkerEvent::PicturePicked(picture.map(|path| path.display().to_string())),
                Err(e) => WorkerEvent::Problem(format!("Could not open the file picker: {e}")),
            }),
            Action::StartCall { config, options } => {
                self.hang_up();
                let proxy = self.proxy.clone();
                let started = Call::start(*config, *options, move |event| {
                    let _ = proxy.send_event(WorkerEvent::Call(event));
                });
                match started {
                    Ok(call) => self.call = Some(call),
                    Err(e) => {
                        let _ = self.proxy.send_event(WorkerEvent::Call(CallEvent::Ended(e.to_string())));
                    }
                }
            }
            Action::EndCall => self.hang_up(),
            Action::Speech(asked) => self.voice.run(asked, &self.shell.config),
            Action::Say(text) => {
                if let Some(call) = &self.call {
                    call.say(&text);
                }
            }
            Action::FinishReply => {
                if let Some(call) = &self.call {
                    call.finish_reply();
                }
            }
            Action::StopSpeaking => {
                if let Some(call) = &self.call {
                    call.stop_speaking();
                }
            }
            Action::Mute(muted) => {
                if let Some(call) = &self.call {
                    call.set_muted(muted);
                }
            }
            Action::SetTheme(scheme) => self.set_scheme(scheme),
            Action::OpenDataDir => {
                if let Ok(dir) = Config::dir() {
                    // The folder may not exist before the first save.
                    let _ = std::fs::create_dir_all(&dir);
                    if let Err(e) = platform::open_folder(&dir) {
                        log::error(format!("cannot open the data folder: {e}"));
                    }
                }
            }
            Action::OpenLink(url) => {
                // Only web and mail links: a reply must never launch local programs.
                let safe = ["https://", "http://", "mailto:"].iter().any(|scheme| url.starts_with(scheme));
                if safe && let Err(e) = platform::open_url(&url) {
                    log::error(format!("cannot open link: {e}"));
                }
            }
            Action::OpenFile(path) => {
                if let Err(e) = platform::open_file(&path) {
                    self.shell.notify(format!("Cannot open {}: {e}", path.display()));
                }
            }
            Action::Update(job) => {
                let proxy = self.proxy.clone();
                self.spawn(move || {
                    let said = |report| {
                        let _ = proxy.send_event(WorkerEvent::Update(report));
                    };
                    WorkerEvent::Update(update::run(job, &said))
                });
            }
            Action::InstallUpdate(staged) => match staged.install() {
                // Closing as on Quit, so everything is saved; the new version starts after.
                Ok(start) => {
                    self.restart = Some(start);
                    let _ = self.proxy.send_event(WorkerEvent::Quit);
                }
                Err(why) => self.shell.update_failed(why),
            },
            Action::Copy(text) => copy(&mut self.clipboard, &text),
            Action::Notify(notice) => self.tell(notice),
        }
    }

    /// Stops the turn of `session`, dropping what its agent's process was handed meanwhile (`cancel_queued`),
    /// or only its step in progress, so that the process reads that at once.
    fn halt(&mut self, session: &str, cancel_queued: bool) {
        // Not started yet: its worktree is still being made ready, or its process is taking another model.
        if self.preparing.remove(session) || self.retuning.remove(session).is_some() {
            self.emitter(session)(AgentEvent::TurnEnded { problem: None });
        }
        // An API turn ends either way; the shell sends what it had not read as the next message.
        if let Some(turn) = self.turns.get(session) {
            turn.stop();
        }
        if let Some(live) = self.live.get(session) {
            live.interrupt(cancel_queued);
        }
    }

    /// Lets go of whatever runs the turn of `session`, which the shell has ended: an engine that was asked
    /// to stop and did not. What it says from now on is not heard (it could begin a turn nobody asked for,
    /// or end the next one), an API turn is told once more to stop, and an account's process is closed.
    fn abandon(&mut self, session: &str) {
        self.renew(session);
        self.preparing.remove(session);
        self.retuning.remove(session);
        if let Some(turn) = self.turns.remove(session) {
            turn.stop();
        }
        // Its worktree is let go once the process has ended.
        let lease = self.leases.remove(session);
        if let Some(live) = self.live.remove(session) {
            retire(live, lease);
        }
    }

    /// Opens the own sign-in of `tool`, in a terminal the user sees: the app only starts it.
    fn sign_in(&mut self, title: &str, login: Option<atroxabot_core::TerminalCommand>, tool: &str) {
        let started =
            login.ok_or_else(|| format!("{tool} is not installed.")).and_then(|login| in_terminal(title, &login));
        if let Err(e) = started {
            self.shell.notify(format!("The sign-in could not be opened: {e}"));
        }
    }

    /// Ends the voice call, if there is one. Its devices are let go on
    /// another thread, which may take a moment.
    fn hang_up(&mut self) {
        if let Some(call) = self.call.take() {
            let _ = std::thread::Builder::new().name("atroxabot-hangup".into()).spawn(move || call.end());
        }
    }

    /// The connections to the user's MCP servers as the settings have them
    /// now: made again when the settings changed, the old ones stopped.
    fn mcp_hub(&mut self) -> Option<McpHub> {
        let servers = &self.shell.config.mcp;
        if self.mcp.as_ref().is_none_or(|(made_from, _)| made_from != servers) {
            if let Some((_, old)) = self.mcp.take() {
                // Stopping servers waits for them: not on this thread.
                let _ = std::thread::Builder::new().name("atroxabot-mcp-close".into()).spawn(move || old.close());
            }
            self.mcp = McpHub::new(servers).map(|hub| (servers.clone(), hub));
        }
        self.mcp.as_ref().map(|(_, hub)| hub.clone())
    }

    /// Answers the latest prompt of `session`. One that works in a
    /// worktree waits for it to be there first: made on its first message,
    /// made again if it was cleaned up since.
    fn send(
        &mut self,
        agent: &Agent,
        connection: &Connection,
        model: Option<Box<Model>>,
        session: Session,
        text: &str,
    ) {
        // With a hold on it already (its agent's process is up), it is there.
        if session.worktree.is_none() || self.leases.contains_key(&session.id) {
            self.start_turn(agent, connection, model, session, text);
            return;
        }
        let id = session.id.clone();
        self.renew(&id);
        self.preparing.insert(id.clone());
        self.emitter(&id)(AgentEvent::Status("Getting its worktree ready…".to_owned()));
        let generation = self.generations.get(&id).copied().unwrap_or_default();
        let pending = Box::new(Pending {
            agent: agent.clone(),
            connection: connection.clone(),
            model,
            session,
            text: text.to_owned(),
        });
        self.spawn(move || {
            let prepared = worktree::prepare(&pending.session);
            WorkerEvent::WorktreeReady { pending, generation, prepared }
        });
    }

    /// Starts the turn answering the latest prompt of `session`.
    fn start_turn(
        &mut self,
        agent: &Agent,
        connection: &Connection,
        model: Option<Box<Model>>,
        session: Session,
        text: &str,
    ) {
        let id = session.id.clone();
        if session.lead.is_some()
            && let Err(e) = atroxabot_core::lead::lay_desk()
        {
            // The engine says it better, where it cannot start without.
            log::error(format!("could not make the lead's desk: {e}"));
        }
        let (files, by) = sent_along(&session);
        if connection.kind.is_account() {
            if !self.live.contains_key(&id) {
                self.renew(&id);
            }
            let mut emit = self.emitter(&id);
            // One process serves the session until it is closed or its agent changes. Another model or
            // effort is no reason to start one again: Codex takes both with every turn, Antigravity and Grok set
            // them as a turn starts, and a running Claude Code is asked to change, the message going once
            // it has (`retuned`).
            match self.live.get(&id) {
                Some(Live::Codex(live)) => live.retune(&agent.model, &agent.effort),
                Some(Live::Acp(live)) => live.retune(&agent.model, &agent.effort),
                Some(Live::Claude(live)) if !live.runs_with(&agent.model, &agent.effort) => {
                    let (proxy, changed) = (self.proxy.clone(), id.clone());
                    let asked = live.retune(&agent.model, &agent.effort, move |outcome| {
                        let _ = proxy.send_event(WorkerEvent::Retuned { session: changed, outcome });
                    });
                    let pending = Box::new(Pending {
                        agent: agent.clone(),
                        connection: connection.clone(),
                        model,
                        session,
                        text: text.to_owned(),
                    });
                    self.retuning.insert(id.clone(), pending);
                    if let Err(e) = asked {
                        // It is gone: one started anew answers.
                        self.retuned(&id, &Err(e.to_string()));
                    }
                    return;
                }
                _ => {}
            }
            let servers = &self.shell.config.mcp;
            let sent = if let Some(live) = self.live.get(&id) {
                live.send(text, &files, by)
            } else {
                let started = match connection.kind {
                    ConnectionKind::Codex => {
                        CodexAgent::connect(agent, connection, &session, servers, self.emitter(&id))
                            .map(Live::Codex)
                            .map_err(|e| e.to_string())
                    }
                    ConnectionKind::Antigravity => {
                        atroxabot_core::connect_antigravity(agent, connection, &session, servers, self.emitter(&id))
                            .map(Live::Acp)
                            .map_err(|e| e.to_string())
                    }
                    ConnectionKind::Grok => {
                        atroxabot_core::connect_grok(agent, connection, &session, servers, self.emitter(&id))
                            .map(Live::Acp)
                            .map_err(|e| e.to_string())
                    }
                    _ => {
                        let mcp = atroxabot_core::claude_mcp_config(servers);
                        let suggest = self.shell.suggesting();
                        ClaudeAgent::connect(agent, connection, &session, mcp, suggest, self.emitter(&id))
                            .map(Live::Claude)
                            .map_err(|e| e.to_string())
                    }
                };
                started.and_then(|live| {
                    let sent = live.send(text, &files, by);
                    self.live.insert(id.clone(), live);
                    sent
                })
            };
            if let Err(e) = sent {
                if let Some(live) = self.live.remove(&id) {
                    retire(live, self.leases.remove(&id));
                }
                let who = match connection.kind {
                    ConnectionKind::Codex => "Codex",
                    ConnectionKind::Antigravity => "Antigravity",
                    ConnectionKind::Grok => "Grok Build",
                    _ => "The Claude Agent",
                };
                fail(&mut emit, format!("{who} could not be reached: {e}"));
            }
            return;
        }
        let engine = self.api_engine(agent, connection, model, &session);
        let (control, inbox) = Control::new();
        self.turns.insert(id.clone(), control);
        self.renew(&id);
        let mut emit = self.emitter(&id);
        let spawned = std::thread::Builder::new().name("atroxabot-turn".into()).spawn(move || {
            let mut session = session;
            engine.run(&mut session, &inbox, &mut emit);
        });
        if let Err(e) = spawned {
            self.turns.remove(&id);
            fail(self.emitter(&id), format!("The turn could not be started: {e}"));
        }
    }

    /// A session's Claude Code answered the change of model or effort its
    /// message waits for. Having taken it, it is sent the message; one
    /// that did not, or is gone, is closed and one started anew answers,
    /// with what was chosen. A message stopped meanwhile no longer goes.
    fn retuned(&mut self, session: &str, outcome: &Result<(), String>) {
        let Some(pending) = self.retuning.remove(session) else { return };
        let Pending { agent, connection, model, session: saved, text } = *pending;
        if let Err(why) = outcome {
            log::error(format!("session {session}: Claude Code did not take another model or effort: {why}"));
        }
        let (files, by) = sent_along(&saved);
        let sent = outcome.is_ok() && self.live.get(session).is_some_and(|live| live.send(&text, &files, by).is_ok());
        if !sent {
            self.run(Action::CloseLive(session.to_owned()));
            self.send(&agent, &connection, model, saved, &text);
        }
    }

    /// The engine that answers an API session: with the system prompt the
    /// session was started with (rendered now, at its first turn), the
    /// skills it began with, its background commands and its approvals.
    fn api_engine(
        &mut self,
        agent: &Agent,
        connection: &Connection,
        model: Option<Box<Model>>,
        session: &Session,
    ) -> ApiEngine {
        let id = session.id.clone();
        let library = Library::open().ok();
        let skill_set = self
            .skill_sets
            .entry(id.clone())
            .or_insert_with(|| Arc::new(library.as_ref().map(Library::skills).unwrap_or_default()));
        let jobs = Arc::clone(self.jobs.entry(id.clone()).or_default());
        let mut workspace = Workspace::new(&session.folder(), agent.memory_dir().as_deref()).with_jobs(jobs);
        if let Some(library) = &library {
            workspace = workspace.with_skills(&library.skills_dir(), Arc::clone(skill_set));
        }
        // A model the provider lists without pictures among its inputs is not shown any.
        workspace.blind = session.blind
            || model.as_ref().is_some_and(|model| {
                !model.input_types.is_empty() && !model.input_types.iter().any(|kind| kind == "image")
            });
        // A lead looks at what its sessions did, in their folders and worktrees.
        workspace.reach = atroxabot_core::lead::reach(session);
        let system = if session.system.is_empty() {
            let lead = session.lead.map_or("", |_| atroxabot_core::lead::PROMPT);
            format!(
                "{}{lead}",
                agent.api_system_prompt(&session.folder(), &session.project(), &session.worktree_note())
            )
        } else {
            session.system.clone()
        };
        ApiEngine {
            client: client_for(connection),
            model: agent.model.clone(),
            effort: Some(agent.effort.clone()).filter(|effort| !effort.is_empty()),
            system,
            workspace,
            autonomy: agent.autonomy,
            // Anthropic's own web tools, which run on its side. DeepSeek's search is a tool the
            // engine runs, offered where its client says so (`Client::searches`).
            web: connection.kind == ConnectionKind::ClaudeApi,
            pricing: model.map(|model| *model),
            approved: Arc::clone(self.approved.entry(id).or_default()),
            mcp: self.mcp_hub(),
        }
    }

    /// `/compact` for an API session: its conversation is summarised now,
    /// as a turn of its own that adds no message.
    fn compact(&mut self, agent: &Agent, connection: &Connection, model: Option<Box<Model>>, session: Session) {
        let id = session.id.clone();
        let engine = self.api_engine(agent, connection, model, &session);
        let (control, inbox) = Control::new();
        self.turns.insert(id.clone(), control);
        self.renew(&id);
        let mut emit = self.emitter(&id);
        let spawned = std::thread::Builder::new().name("atroxabot-compact".into()).spawn(move || {
            let mut session = session;
            engine.compact_now(&mut session, &inbox, &mut emit);
        });
        if let Err(e) = spawned {
            self.turns.remove(&id);
            fail(self.emitter(&id), format!("The summary could not be started: {e}"));
        }
    }

    /// Stops the commands `session`'s agent runs in the background; ending
    /// them waits for them, so not on this thread.
    fn stop_jobs(&mut self, session: &str) {
        if let Some(jobs) = self.jobs.remove(session) {
            let _ = std::thread::Builder::new().name("atroxabot-jobs".into()).spawn(move || jobs.stop_all());
        }
    }

    /// Creates the renderer again after the GPU was lost (a driver reset or
    /// update, a GPU switch), with fresh atlases: theirs lived on the old
    /// device. Tries again every [`GPU_RETRY`] while it fails.
    fn recover_gpu(&mut self) {
        if self.gpu_retry.is_some_and(|at| at > Instant::now()) {
            return;
        }
        // The lost one goes first: a window takes one swapchain at a time, and the new one's would be refused.
        self.renderer = None;
        match block_on(Renderer::new(Arc::clone(&self.window), self.display.clone())) {
            Ok(mut renderer) => {
                self.atlas.clear();
                self.images = ImageAtlas::new(renderer.most_side());
                self.gpu_retry = None;
                let size = self.window.inner_size();
                renderer.resize(size.width, size.height);
                self.renderer = Some(renderer);
            }
            Err(e) => {
                log::error(format!("cannot restore the GPU: {e}"));
                self.gpu_retry = Some(Instant::now() + GPU_RETRY);
            }
        }
    }

    /// What the window shows is not to be relied on: the next frame is drawn, even one like the last.
    fn forget_frame(&mut self) {
        if let Some(renderer) = &mut self.renderer {
            renderer.forget();
        }
    }

    /// Builds one frame, and presents it unless the window shows just that.
    fn frame(&mut self) {
        if self.renderer.as_ref().is_none_or(Renderer::is_lost) {
            self.recover_gpu();
        }
        (self.redraw_at, self.look_at, self.hold) = (None, None, None);
        // What cannot be seen is not drawn, and nothing asks for the next frame: showing the window again
        // (restoring it, from the tray, or uncovered) draws it.
        if self.unseen() {
            return;
        }
        let now = Instant::now();
        if self.put_off(now) {
            return;
        }
        // After a rest nothing was under way: what sets off now does so from its first moment, not from
        // where it would be had it moved all along.
        let most = if self.ui.animating { 0.05 } else { 1.0 / 60.0 };
        let dt = (now - self.last_frame).as_secs_f32().min(most);
        self.last_frame = now;
        self.ui.begin(dt, (now - self.start).as_secs_f32());

        // Cross-fade between colour schemes with a smoothstep ease.
        let target = self.scheme.palette();
        self.palette = match &mut self.fade {
            Some((from, progress)) if *progress < 1.0 => {
                *progress = (*progress + dt / THEME_FADE_SECS).min(1.0);
                let eased = *progress * *progress * (3.0 - 2.0 * *progress);
                self.ui.animating = true;
                from.mix(target, eased)
            }
            _ => {
                self.fade = None;
                *target
            }
        };

        let scale = self.scale();
        let view = self.view();
        let maximized = self.window.is_maximized();
        let mut actions = Vec::new();
        // What is due is done before it is drawn (a busy app never sleeps long enough for its timer).
        self.shell.tick(&mut actions);
        let mut command = None;
        // A second pass runs only if the glyph atlas overflowed mid-frame.
        for _ in 0..2 {
            let mut painter = Painter::new(
                &self.fonts,
                (&mut self.atlas, &mut self.images),
                &mut self.instances,
                scale,
                view,
                &self.palette,
            );
            self.shell.draw(&mut painter, &mut self.ui, view, self.scheme, &mut actions);
            command = command.or(titlebar::draw(&mut painter, &mut self.ui, view, maximized));
            if !painter.atlas_full {
                break;
            }
            // The first pass already acted on this frame's input; the redraw
            // must not act on it twice.
            self.atlas.clear();
            self.ui.end();
        }

        match command {
            Some(Command::Minimize) => self.window.set_minimized(true),
            Some(Command::Maximize) => self.window.set_maximized(!maximized),
            Some(Command::Close) => self.closing = true,
            None => {}
        }
        let drawn = self.renderer.as_mut().map_or(Frame::Skipped, |renderer| {
            renderer.render(
                &mut self.instances,
                &mut self.atlas.uploads,
                &mut self.images.uploads,
                scale,
                self.palette.panel,
            )
        });
        self.ui.end();
        self.same = drawn == Frame::Same;
        if drawn == Frame::Retry {
            // The surface was set up again: draw this frame onto it.
            self.window.request_redraw();
        }
        if !self.shown {
            self.shown = true;
            // Windows shows a window as it maximizes it: only now, drawn.
            if cfg!(windows) && window_state(self.shell.config.window.as_deref()).1 {
                self.window.set_maximized(true);
            }
            self.window.set_visible(true);
            // Some platforms refuse to present to a hidden surface; draw
            // again now that the window is visible.
            self.forget_frame();
            self.window.request_redraw();
        }
        if self.cursor != self.ui.cursor {
            self.cursor = self.ui.cursor;
            self.window.set_cursor(self.cursor);
        }
        // Keep the input method's candidate window next to the caret.
        let area = self.shell.ime_area();
        if area != self.ime_area {
            self.ime_area = area;
            if let Some(r) = area {
                let z = f32::from(self.zoom) / 100.0;
                self.window
                    .set_ime_cursor_area(LogicalPosition::new(r.x * z, r.y * z), LogicalSize::new(r.w * z, r.h * z));
            }
        }
        self.apply(actions);
        // One worker per frame's misses, decoding them in turn, so a page
        // of images never decodes dozens at once.
        self.images.close_unused();
        let mut wanted = self.images.take_wanted();
        if let Some(last) = wanted.pop() {
            let proxy = self.proxy.clone();
            self.spawn(move || {
                for key in wanted {
                    let pixels = image::thumbnail(&key);
                    let _ = proxy.send_event(WorkerEvent::Thumbnail(key, pixels));
                }
                let pixels = image::thumbnail(&last);
                WorkerEvent::Thumbnail(last, pixels)
            });
        }
        let busy = self.shell.is_busy();
        if self.ui.animating || (busy && !self.ui.still) {
            if drawn == Frame::Skipped {
                self.redraw_at = Some(Instant::now() + SKIPPED_RETRY);
            } else if self.ui.animating {
                self.window.request_redraw();
            } else {
                // Only a working agent's face moves, slowly: not drawn at every refresh of the screen.
                self.redraw_at = Some(now + frame_interval(self.refresh, BUSY_FPS));
            }
        } else if busy {
            // Held still for less motion: only how long it has worked changes, once a second.
            self.redraw_at = Some(now + Duration::from_secs(1));
        }
    }

    /// Whether the frame asked for now waits. After one that looked as the one before it does, for the
    /// screen's next refresh: presenting is what holds a frame back otherwise, and a mouse moves many times
    /// between two. And it does when the window does not have the keyboard: under other windows it is
    /// drawn once in a long while, and looked at again soon; seen with the mouse elsewhere, at a watcher's
    /// pace. With the mouse over it nothing waits. A working agent otherwise has the whole window drawn many
    /// times a second for nobody.
    fn put_off(&mut self, now: Instant) -> bool {
        self.covered = false;
        if !self.shown {
            return false;
        }
        if self.same
            && let Some(next) = due(self.last_frame, now, refresh_time(self.refresh))
        {
            (self.redraw_at, self.hold) = (Some(next), Some(next));
            return true;
        }
        if self.ui.focused {
            return false;
        }
        let sight = match self.sight {
            Some((at, sight)) if now.saturating_duration_since(at) < LOOK => sight,
            _ => {
                let sight = sight::look(&self.window, self.ui.mouse.0 > f32::MIN);
                self.sight = Some((now, sight));
                sight
            }
        };
        let since = now.saturating_duration_since(self.last_frame);
        match sight {
            Sight::Covered if since < COVERED_FRAME => {
                (self.covered, self.look_at) = (true, Some(now + LOOK));
                true
            }
            Sight::Open if since < UNFOCUSED_FRAME => {
                let next = self.last_frame + UNFOCUSED_FRAME;
                (self.redraw_at, self.hold) = (Some(next), Some(next));
                true
            }
            Sight::Covered | Sight::Open | Sight::Pointed => false,
        }
    }

    /// Whether the user put the window away: in the tray or minimised, not merely behind another.
    fn put_away(&self) -> bool {
        let minimised =
            self.window.is_minimized() == Some(true) || self.renderer.as_ref().is_some_and(Renderer::is_hidden);
        // An app macOS hides keeps its windows as they are: that they cannot be seen is all it says.
        self.hidden || minimised || (cfg!(target_os = "macos") && self.occluded)
    }

    /// Whether the window cannot be seen: minimised, in the tray, or (where the platform says) covered.
    /// The first frame is drawn regardless: it is what shows the window.
    fn unseen(&self) -> bool {
        self.shown && (self.hidden || self.occluded || self.renderer.as_ref().is_some_and(Renderer::is_hidden))
    }

    /// How long the event loop may sleep: until the caret blinks next, a
    /// tooltip shows, or something the shell waits for is due.
    pub fn control_flow(&self) -> ControlFlow {
        match self.window_due().into_iter().chain(self.pill_at).min() {
            Some(at) => ControlFlow::WaitUntil(at),
            None => ControlFlow::Wait,
        }
    }

    /// When the window or the shell next has something due, if ever.
    fn window_due(&self) -> Option<Instant> {
        // Unseen, nothing on screen is due: the caret, a tooltip and the next frame wait until it is seen.
        let away = self.unseen() || self.put_away();
        let seen = !away && !self.covered;
        let blink = (seen && self.ui.focused)
            .then(|| self.last_frame + Duration::from_secs_f32(self.ui.next_blink().max(0.01)));
        // A tooltip shows once the mouse has rested a moment, with nothing else moving.
        let tip =
            self.ui.next_tip().filter(|_| seen).map(|left| self.last_frame + Duration::from_secs_f32(left.max(0.01)));
        // A session going on after a usage limit, or a limit's notice going: the clock is looked at once a
        // minute meanwhile (a sleeping computer stops the event loop's own), and what counts down is redrawn.
        let due = self.shell.next_wake().map(|at| {
            let left = at.saturating_sub(atroxabot_core::unix_now()).clamp(1, 60);
            Instant::now() + Duration::from_secs(left)
        });
        let next_frame = self.redraw_at.filter(|_| seen);
        // While a frame is put off, waking for the screen any sooner would only spin.
        let screen = blink.into_iter().chain(tip).chain(next_frame).min();
        let screen = screen.map(|at| self.hold.map_or(at, |hold| at.max(hold)));
        // These are done as a frame is, and one put away gets none: past due, they would only spin.
        let looks = self.gpu_retry.into_iter().chain(self.look_at).filter(|_| !away);
        screen.into_iter().chain(looks).chain(due).min()
    }

    /// A timer fired: does what the shell has due, and redraws for the caret.
    pub fn wake(&mut self) {
        let now = Instant::now();
        if self.pill_at.is_some_and(|at| at <= now) {
            self.float();
            // It was the pill's alone: the window shows nothing new.
            if self.window_due().is_none_or(|at| at > now) {
                return;
            }
        }
        let mut actions = Vec::new();
        self.shell.tick(&mut actions);
        self.apply(actions);
        self.window.request_redraw();
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.hang_up();
        // The agents' processes end with the app.
        for (_, live) in self.live.drain() {
            live.close();
        }
        for turn in self.turns.values() {
            turn.stop();
        }
        // So do the commands API agents left running, even those a turn still holds.
        for (_, jobs) in self.jobs.drain() {
            jobs.stop_all();
        }
        if let Some((_, hub)) = self.mcp.take() {
            hub.close();
        }
        // The next start opens the window as it was closed. A minimized
        // window tells nothing, and a maximized one keeps its normal size.
        if self.window.is_minimized() == Some(true) {
            return;
        }
        // macOS's green button makes it fullscreen: as good as maximized.
        let maximized = self.window.is_maximized() || self.window.fullscreen().is_some();
        let (mut size, _) = window_state(self.shell.config.window.as_deref());
        if !maximized {
            let logical = self.window.inner_size().to_logical::<f64>(self.window.scale_factor());
            size = (logical.width.round() as u32, logical.height.round() as u32);
        }
        let state = format!("{}x{}{}", size.0, size.1, if maximized { " maximized" } else { "" });
        if self.shell.config.window.as_deref() != Some(state.as_str()) {
            self.shell.config.window = Some(state);
            // The writer, dropped after this, finishes the write.
            self.save_config();
        }
    }
}

/// The user's own pictures of providers: the image files in the data
/// folder's `icons`, by their names without the extension, in lower case.
fn provider_icons() -> HashMap<String, String> {
    let Ok(dir) = Config::dir().map(|dir| dir.join("icons")) else { return HashMap::new() };
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path());
    let pictures = files.filter(|path| {
        let extension = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_lowercase();
        ["png", "jpg", "jpeg", "webp"].contains(&extension.as_str())
    });
    pictures.filter_map(|path| Some((path.file_stem()?.to_str()?.to_lowercase(), path.display().to_string()))).collect()
}

/// The agent's process of a session: the Claude Code, the Codex, or the Antigravity or Grok Build the user
/// installed.
enum Live {
    Claude(ClaudeAgent),
    Codex(CodexAgent),
    Acp(AcpAgent),
}

impl Live {
    /// Sends a message, with the files that go with it. Claude Code is told whether the user wrote it.
    fn send(&self, text: &str, files: &[String], by: Sender) -> Result<(), String> {
        match self {
            Self::Claude(agent) => agent.send(text, files, by).map_err(|e| e.to_string()),
            Self::Codex(agent) => agent.send(text, files).map_err(|e| e.to_string()),
            Self::Acp(agent) => agent.send(text, files).map_err(|e| e.to_string()),
        }
    }

    /// Hands it a message the user wrote while it works.
    fn follow_up(&self, message: FollowUp) {
        // Fails only if the process is gone, which ends the turn.
        match self {
            Self::Claude(agent) => drop(agent.follow_up(message)),
            Self::Codex(agent) => drop(agent.follow_up(message)),
            Self::Acp(agent) => drop(agent.follow_up(message)),
        }
    }

    /// Stops the turn in progress; what was handed over and not read yet is
    /// dropped when `cancel_queued`. (Codex, Antigravity and Grok keep none: the app sends it again.)
    fn interrupt(&self, cancel_queued: bool) {
        match self {
            Self::Claude(agent) => agent.interrupt(cancel_queued),
            Self::Codex(agent) => agent.interrupt(),
            Self::Acp(agent) => agent.interrupt(),
        }
    }

    /// Answers the approval `id`.
    fn decide(&self, id: &str, verdict: Verdict) {
        match self {
            Self::Claude(agent) => agent.decide(id, verdict),
            Self::Codex(agent) => agent.decide(id, verdict),
            Self::Acp(agent) => agent.decide(id, verdict),
        }
    }

    /// Asks for a guess at the user's next message, of an agent that guesses when asked. (Claude Code
    /// guesses by itself; Antigravity and Grok are never asked anything a person did not send.)
    fn suggest(&self) {
        if let Self::Codex(agent) = self {
            agent.suggest();
        }
    }

    /// Asks what the context holds, of an agent that can say.
    fn ask_context(&self) {
        if let Self::Claude(agent) = self {
            agent.ask_context();
        }
    }

    /// Ends the process, waiting for it.
    fn close(&self) {
        match self {
            Self::Claude(agent) => agent.close(),
            Self::Codex(agent) => agent.close(),
            Self::Acp(agent) => agent.close(),
        }
    }
}

/// The files that go with a message for the ones the user `picked`: each as
/// it is, but for a picture too large for a model, which goes as a smaller
/// copy in the app's own folder (`atroxabot_core::picture`). A pasted
/// picture such a copy stands in for is the app's own file, and goes.
/// Scaling a large picture takes a moment: not for the UI thread.
fn attachable(picked: Vec<PathBuf>) -> Vec<String> {
    let folder = Config::dir().map(|dir| dir.join("attachments")).ok();
    let sent = |path: PathBuf| {
        let Some(folder) = &folder else { return path };
        let sent = atroxabot_core::picture::sendable(&path, folder);
        if sent != path && path.starts_with(folder) {
            let _ = std::fs::remove_file(&path);
        }
        sent
    };
    picked.into_iter().map(|path| sent(path).display().to_string()).collect()
}

/// The files the latest prompt of `session` sends along, and who wrote it.
fn sent_along(session: &Session) -> (Vec<String>, Sender) {
    match session.entries.last() {
        Some(atroxabot_core::Entry::User { files, by, .. }) => (files.clone(), *by),
        _ => (Vec::new(), Sender::User),
    }
}

/// Runs `command` in a terminal the user sees, its window named `title`.
fn in_terminal(title: &str, command: &atroxabot_core::TerminalCommand) -> Result<(), String> {
    platform::run_in_terminal(title, &command.program, &command.args, &command.env).map_err(|e| e.to_string())
}

/// Lets an agent's process go on another thread: closing it waits for
/// the process, which the UI must not. The hold on the worktree it worked
/// in, if any, ends once it has.
fn retire(live: Live, lease: Option<worktree::Lease>) {
    let _ = std::thread::Builder::new().name("atroxabot-retire".into()).spawn(move || {
        live.close();
        drop(lease);
    });
}

/// Ends a turn that could not start, with `problem` as the reply the user reads.
fn fail(mut emit: impl FnMut(AgentEvent), problem: String) {
    emit(AgentEvent::ReplyStarted);
    emit(AgentEvent::ReplyEnded {
        raw: Vec::new(),
        wire: atroxabot_core::Wire::default(),
        model: String::new(),
        usage: atroxabot_core::Usage::default(),
        cost: 0.0,
        problem: problem.clone(),
    });
    emit(AgentEvent::TurnEnded { problem: Some(problem) });
}

/// The client for an API connection: Messages for a Claude API one
/// (whatever its address), and what the address says otherwise.
fn client_for(connection: &Connection) -> Client {
    let client = Client::new(&connection.base_url, connection.api_key.clone());
    if connection.kind == ConnectionKind::ClaudeApi { client.speaking_messages() } else { client }
}

/// The zoom after the primary modifier plus `key`, or `None` if it is not
/// a zoom key: `+` (or `=`, unshifted on many layouts) in, `-` out, `0` back
/// to 100%.
fn zoomed(zoom: u16, key: &Key) -> Option<u16> {
    let Key::Character(c) = key else { return None };
    let zoom = match c.as_str() {
        "+" | "=" => zoom.saturating_add(ZOOM_STEP),
        "-" => zoom.saturating_sub(ZOOM_STEP),
        "0" => 100,
        _ => return None,
    };
    Some(zoom.clamp(ZOOM.0, ZOOM.1))
}

/// Whether `key` is the letter `letter`, in either case.
fn is_key(key: &Key, letter: &str) -> bool {
    matches!(key, Key::Character(c) if c.eq_ignore_ascii_case(letter))
}

/// The refresh rate of `window`'s screen in millihertz, when the platform says.
fn refresh_rate(window: &Window) -> Option<u32> {
    window.current_monitor().and_then(|screen| screen.refresh_rate_millihertz())
}

/// From one refresh of the screen to the next: one of sixty a second when its rate is unknown.
fn refresh_time(refresh_millihertz: Option<u32>) -> Duration {
    Duration::from_secs(1000) / refresh_millihertz.filter(|rate| *rate >= 1000).unwrap_or(60_000)
}

/// How long the next frame waits to show something at `fps` frames a second or a little more: until
/// half a refresh before a whole number of the screen's refreshes has passed (one, when it refreshes no
/// faster than that), so that the frame is asked for in time for that refresh and not just after it. The
/// frame time of `fps` itself when the screen's rate is unknown.
fn frame_interval(refresh_millihertz: Option<u32>, fps: f64) -> Duration {
    let Some(hz) = refresh_millihertz.map(|rate| f64::from(rate) / 1000.0).filter(|hz| *hz >= 1.0) else {
        return Duration::from_secs_f64(1.0 / fps);
    };
    // A screen at 59.94 Hz is one of sixty.
    let refreshes = (hz / fps + 0.05).floor().max(1.0);
    Duration::from_secs_f64((refreshes - 0.5) / hz)
}

/// When a frame that is to follow the one drawn at `drawn` by `gap` at the soonest is due, at `now`:
/// `None` when that time has come.
fn due(drawn: Instant, now: Instant, gap: Duration) -> Option<Instant> {
    Some(drawn + gap).filter(|at| *at > now)
}

/// The smallest the window may be at `zoom` (percent): the interface is
/// drawn larger, so the window is too, and the layout fits as at 100%;
/// but never more than most of `screen`, so a zoomed window still fits.
fn min_size(zoom: u16, screen: Option<winit::monitor::MonitorHandle>) -> LogicalSize<f64> {
    let z = f64::from(zoom) / 100.0;
    let (mut w, mut h) = (f64::from(MIN_WINDOW_SIZE.0) * z, f64::from(MIN_WINDOW_SIZE.1) * z);
    if let Some(screen) = screen {
        let room: LogicalSize<f64> = screen.size().to_logical(screen.scale_factor());
        (w, h) = (w.min(room.width * 0.9), h.min(room.height * 0.9));
    }
    LogicalSize::new(w, h)
}

/// Logical size and maximized state of the window from the config's
/// `window` (`1200x800`, `1200x800 maximized`); the first-start size when
/// absent or unreadable.
fn window_state(saved: Option<&str>) -> ((u32, u32), bool) {
    let saved = saved.unwrap_or_default();
    let (size, state) = saved.split_once(' ').unwrap_or((saved, ""));
    let size = size.split_once('x').and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)));
    let (w, h) = size.unwrap_or(WINDOW_SIZE);
    // Never smaller than allowed, nor absurdly large from an edited file.
    ((w.clamp(MIN_WINDOW_SIZE.0, 16_384), h.clamp(MIN_WINDOW_SIZE.1, 16_384)), state == "maximized")
}

/// A file write for the [`Writer`] thread.
enum Job {
    SaveSession(Box<Session>),
    /// Take what reading a session found of its files, so its next save adds to them.
    AdoptSession(String, Kept),
    /// Let go of what is kept of a session's files.
    ForgetSession(String),
    DeleteSession(String),
    SaveConfig(Box<Config>),
    SaveAgent(Records, Box<Agent>),
    DeleteAgent(Records, String),
    /// Remove, from an agent's notes folder, its notes on the project in a folder, or without one
    /// the notes folder with all it holds.
    ForgetNotes(PathBuf, Option<String>),
    /// Write the usage log from the saved sessions, unless there is one already.
    StartUsageLog,
    /// Add a response's usage to the log.
    LogUsage(Box<Record>),
    /// Keep the accounts' plan limits.
    SaveLimits(HashMap<String, Limits>),
    /// Keep what models the accounts offer.
    SaveModels(KnownModels),
    /// List the saved sessions and send them back, with how many files
    /// could not be read.
    ListSessions(mpsc::Sender<(Vec<SessionSummary>, usize)>),
    /// Say that everything queued before this is written: what waits to read a session goes on.
    Written(mpsc::Sender<()>),
}

/// Tells the user about a write that failed; called on the writer thread.
type Report = Arc<dyn Fn(String) + Send + Sync>;

impl Job {
    /// Whether the job reads or writes the files of the session `id`, or what the store keeps of them.
    fn touches(&self, id: &str) -> bool {
        match self {
            Self::SaveSession(session) => session.id == id,
            Self::AdoptSession(session, _) | Self::ForgetSession(session) | Self::DeleteSession(session) => {
                session == id
            }
            // Both read every session, and whoever waits for what is written reads one.
            Self::StartUsageLog | Self::ListSessions(_) | Self::Written(_) => true,
            Self::SaveConfig(_)
            | Self::SaveAgent(..)
            | Self::DeleteAgent(..)
            | Self::ForgetNotes(..)
            | Self::LogUsage(_)
            | Self::SaveLimits(_)
            | Self::SaveModels(_) => false,
        }
    }

    /// Whether this is a save that need not be written, since `queued` (the jobs after it, in
    /// order) saves the same session again before anything else touches it: the newer save holds
    /// all this one does.
    fn superseded(&self, queued: &VecDeque<Self>) -> bool {
        let Self::SaveSession(session) = self else { return false };
        queued.iter().find(|job| job.touches(&session.id)).is_some_and(|job| matches!(job, Self::SaveSession(_)))
    }

    /// Performs the job against `store` (`None`: sessions are not saved).
    /// A failure is logged and handed to `report`, for the user.
    fn run(self, store: Option<&mut SessionStore>, report: &dyn Fn(String)) {
        let result = match (self, store) {
            (Self::SaveSession(session), Some(store)) => store.save(&session).map_err(|e| ("save the session", e)),
            (Self::AdoptSession(id, kept), Some(store)) => {
                store.adopt(&id, kept);
                Ok(())
            }
            (Self::ForgetSession(id), Some(store)) => {
                store.forget(&id);
                Ok(())
            }
            (Self::DeleteSession(id), Some(store)) => store.delete(&id).map_err(|e| ("delete the session", e)),
            (
                Self::SaveSession(_)
                | Self::AdoptSession(..)
                | Self::ForgetSession(_)
                | Self::DeleteSession(_)
                | Self::StartUsageLog,
                None,
            ) => Ok(()),
            (Self::SaveConfig(config), _) => config.save().map_err(|e| ("save the settings", e)),
            (Self::SaveAgent(agents, agent), _) => agents.save(&agent.id, &*agent).map_err(|e| ("save the agent", e)),
            (Self::DeleteAgent(agents, id), _) => agents.delete(&id).map_err(|e| ("delete the agent", e)),
            (Self::ForgetNotes(dir, Some(project)), _) => {
                notes::forget_project(&dir, &project).map_err(|e| ("remove the notes on the project", e))
            }
            (Self::ForgetNotes(dir, None), _) => notes::forget(&dir).map_err(|e| ("remove the agent's notes", e)),
            (Self::StartUsageLog, Some(store)) => Ledger::path()
                .and_then(|path| match Ledger::read(&path) {
                    Some(_) => Ok(()),
                    None => Ledger::collect(&store.all()).write(&path),
                })
                .map_err(|e| ("start the usage log", e)),
            (Self::LogUsage(record), _) => {
                Ledger::path().and_then(|path| Ledger::append(&path, &record)).map_err(|e| ("log what was used", e))
            }
            (Self::SaveLimits(limits), _) => stats::save_limits(&limits).map_err(|e| ("keep the plan limits", e)),
            (Self::SaveModels(models), _) => {
                atroxabot_core::save_models(&models).map_err(|e| ("keep the list of models", e))
            }
            (Self::Written(done), _) => {
                // Whoever waited is gone only if the app is closing.
                let _ = done.send(());
                Ok(())
            }
            (Self::ListSessions(reply), store) => {
                let listed = match store.map(SessionStore::list) {
                    Some(Ok((sessions, errors))) => {
                        for e in &errors {
                            log::error(format!("skipping unreadable session: {e}"));
                        }
                        (sessions, errors.len())
                    }
                    Some(Err(e)) => {
                        log::error(format!("cannot list sessions: {e}"));
                        (Vec::new(), 1)
                    }
                    None => (Vec::new(), 0),
                };
                // The receiver only disappears if the app is exiting.
                let _ = reply.send(listed);
                Ok(())
            }
        };
        if let Err((what, e)) = result {
            log::error(format!("could not {what}: {e}"));
            report(format!("Could not {what}: {e}"));
        }
    }
}

/// Owns the session store on a background thread and performs every file
/// write in the order it was queued, so the UI never waits on the disk.
/// Of several saves of one session waiting together it writes the newest,
/// where nothing else of that session lies between them ([`Job::superseded`]).
/// Dropping it finishes the queue first, so nothing is lost on exit.
struct Writer {
    queue: Option<mpsc::Sender<Job>>,
    thread: Option<JoinHandle<()>>,
    /// Used on the calling thread if the writer thread could not start.
    inline: Option<SessionStore>,
    /// Told about every write that fails.
    report: Report,
}

impl Writer {
    /// Starts the thread for sessions in `dir` (`None`: not saved), telling
    /// `report` about every write that fails.
    fn start(dir: Option<PathBuf>, report: impl Fn(String) + Send + Sync + 'static) -> Self {
        let (queue, jobs) = mpsc::channel::<Job>();
        let report: Report = Arc::new(report);
        let (fallback, theirs) = (dir.clone(), Arc::clone(&report));
        let spawned = std::thread::Builder::new().name("atroxabot-writer".into()).spawn(move || {
            let mut store = dir.map(SessionStore::at);
            let mut waiting = VecDeque::new();
            // Ends once the queue is closed and everything sent before that is done.
            while let Some(job) = waiting.pop_front().or_else(|| jobs.recv().ok()) {
                // What came in meanwhile is looked at with it, to see whether a newer save follows.
                waiting.extend(jobs.try_iter());
                if !job.superseded(&waiting) {
                    job.run(store.as_mut(), &*theirs);
                }
            }
        });
        match spawned {
            Ok(thread) => Self { queue: Some(queue), thread: Some(thread), inline: None, report },
            Err(e) => {
                log::error(format!("cannot start the writer thread, saving on the UI thread: {e}"));
                Self { queue: None, thread: None, inline: fallback.map(SessionStore::at), report }
            }
        }
    }

    /// Queues `job`.
    fn send(&mut self, job: Job) {
        let job = match &self.queue {
            Some(queue) => match queue.send(job) {
                Ok(()) => return,
                // The thread is gone; still don't lose the write.
                Err(mpsc::SendError(job)) => job,
            },
            None => job,
        };
        job.run(self.inline.as_mut(), &*self.report);
    }

    /// Has the saved sessions listed, newest first, with how many files could not be read.
    fn list_sessions(&mut self) -> mpsc::Receiver<(Vec<SessionSummary>, usize)> {
        let (reply, sessions) = mpsc::channel();
        self.send(Job::ListSessions(reply));
        sessions
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // Closing the queue ends the thread once everything is written.
        self.queue = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The OS window decoration style matching `scheme`.
fn window_theme(scheme: Scheme) -> Theme {
    if scheme.is_light() { Theme::Light } else { Theme::Dark }
}

/// Gives the window the app icon for its title bar and taskbar entry.
///
/// Windows loads the sizes `build.rs` embedded, picked for the display's
/// scale; X11 gets the 256px PNG. macOS ignores window icons and Wayland
/// takes them from a `.desktop` file, so both keep the default.
fn set_icon(window: &Window) {
    #[cfg(windows)]
    {
        use winit::platform::windows::{IconExtWindows, WindowExtWindows};
        let scale = window.scale_factor();
        let load = |side: f64| {
            let side = (side * scale).round() as u32;
            winit::window::Icon::from_resource(1, Some(winit::dpi::PhysicalSize::new(side, side))).ok()
        };
        window.set_window_icon(load(16.0));
        window.set_taskbar_icon(load(32.0));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Ok((rgba, w, h)) = atroxabot_core::picture::decode_png(include_bytes!("../assets/icon/256.png"))
        && let Ok(icon) = winit::window::Icon::from_rgba(rgba, w, h)
    {
        window.set_window_icon(Some(icon));
    }
    #[cfg(target_os = "macos")]
    let _ = window;
}

/// Minimal executor for wgpu's initialisation futures.
pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
    struct Unpark(std::thread::Thread);
    impl std::task::Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Arc::new(Unpark(std::thread::current())).into();
    let mut cx = std::task::Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        if let std::task::Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
        std::thread::park();
    }
}

#[cfg(all(test, windows))]
mod lead_live;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_keys_step_and_clamp() {
        let key = |c: &str| Key::Character(c.into());
        assert_eq!(zoomed(100, &key("=")), Some(110));
        assert_eq!(zoomed(100, &key("-")), Some(90));
        assert_eq!(zoomed(150, &key("0")), Some(100));
        assert_eq!(zoomed(ZOOM.1, &key("+")), Some(ZOOM.1), "clamped");
        assert_eq!(zoomed(100, &key("k")), None);
    }

    #[test]
    fn a_working_face_is_drawn_on_whole_refreshes_at_thirty_or_a_little_more() {
        // The refresh the frame lands on, counted from the one before it: asked for half a refresh ahead.
        let refreshes = |millihertz: u32, fps| {
            let wait = frame_interval(Some(millihertz), fps).as_secs_f64();
            (wait * f64::from(millihertz) / 1000.0 + 0.5).round()
        };
        assert_eq!(refreshes(165_000, BUSY_FPS), 5.0, "33 frames a second");
        assert_eq!(refreshes(240_000, BUSY_FPS), 8.0, "30");
        assert_eq!(refreshes(144_000, BUSY_FPS), 4.0, "36");
        assert_eq!(refreshes(59_940, BUSY_FPS), 2.0, "30");
        assert_eq!(refreshes(100_000, BUSY_FPS), 3.0, "33");
        assert_eq!(refreshes(165_000, STREAM_FPS), 2.0, "what an agent says: 83 frames a second");
        assert_eq!(refreshes(59_940, STREAM_FPS), 1.0, "every refresh of a screen that has no more");
        assert_eq!(refreshes(24_000, BUSY_FPS), 1.0, "never more often than the screen refreshes");
        assert_eq!(frame_interval(None, BUSY_FPS), Duration::from_secs_f64(1.0 / 30.0), "unknown: by the clock");
        assert_eq!(frame_interval(Some(0), STREAM_FPS), Duration::from_secs_f64(1.0 / 60.0));
        // After a frame like the last one: a whole refresh, of a screen that says none (or nonsense) a sixtieth.
        assert_eq!(refresh_time(Some(100_000)), Duration::from_millis(10));
        assert_eq!((refresh_time(None), refresh_time(Some(0))), (refresh_time(Some(60_000)), refresh_time(None)));
        // A face at work asks for its next frame at every frame.
        assert_eq!(frames_drawn(165, 1, frame_interval(Some(165_000), BUSY_FPS)), 33);
        assert_eq!(frames_drawn(60, 1, frame_interval(Some(60_000), BUSY_FPS)), 30);
        assert_eq!(frames_drawn(144, 1, frame_interval(Some(144_000), BUSY_FPS)), 36);
    }

    /// The frames drawn a second in `SECONDS` of an agent's words arriving every `every` milliseconds on a
    /// screen refreshing `hz` times a second, when each arrival asks for a frame `gap` after the last one.
    fn frames_drawn(hz: u64, every: u64, gap: Duration) -> u64 {
        const SECONDS: u64 = 4;
        let start = Instant::now();
        let at = |micros: u64| start + Duration::from_micros(micros);
        let (mut last, mut wanted, mut frames) = (start, None::<Instant>, 0);
        // The screen's refreshes, one after the other: a frame asked for is drawn at the next.
        for refresh in 1..=hz * SECONDS {
            let (from, now) = ((refresh - 1) * 1_000_000 / hz, refresh * 1_000_000 / hz);
            for arrival in (from / (every * 1000) + 1)..=(now / (every * 1000)) {
                let asked = at(arrival * every * 1000);
                let frame = due(last, asked, gap).unwrap_or(asked);
                wanted = Some(wanted.map_or(frame, |known| known.min(frame)));
            }
            if wanted.is_some_and(|wanted| wanted <= at(now)) {
                (last, wanted, frames) = (at(now), None, frames + 1);
            }
        }
        frames / SECONDS
    }

    #[test]
    fn words_arriving_often_are_not_each_a_frame() {
        // Words every four milliseconds (a few subagents at work), on a screen at 165 Hz.
        let each = frames_drawn(165, 4, Duration::ZERO);
        assert_eq!(each, 165, "a frame for each arrival is a frame at every refresh");
        let shown = frames_drawn(165, 4, frame_interval(Some(165_000), STREAM_FPS));
        assert!((80..=83).contains(&shown), "the session that is shown: {shown} frames a second");
        let other = frames_drawn(165, 4, frame_interval(Some(165_000), BUSY_FPS));
        assert!((32..=33).contains(&other), "a session in the sidebar: {other} frames a second");
        // Words that come slowly are drawn as they come.
        assert_eq!(frames_drawn(165, 100, frame_interval(Some(165_000), STREAM_FPS)), 10);
        // The time has come: no waiting.
        let now = Instant::now();
        assert_eq!(due(now, now + Duration::from_millis(20), Duration::from_millis(12)), None);
        assert_eq!(due(now, now, Duration::from_millis(12)), Some(now + Duration::from_millis(12)));
    }

    #[test]
    fn the_smallest_window_grows_with_the_zoom() {
        let size = |zoom| {
            let size = min_size(zoom, None);
            (size.width.round() as u32, size.height.round() as u32)
        };
        assert_eq!(size(100), MIN_WINDOW_SIZE);
        assert_eq!(size(150), (1230, 840));
        assert_eq!(size(50), (410, 280));
    }

    #[test]
    fn window_state_survives_odd_input() {
        assert_eq!(window_state(None), (WINDOW_SIZE, false));
        assert_eq!(window_state(Some("1440x900 maximized")), ((1440, 900), true));
        assert_eq!(window_state(Some("10x99999")), ((MIN_WINDOW_SIZE.0, 16_384), false), "clamped");
        assert_eq!(window_state(Some("nonsense")), (WINDOW_SIZE, false));
    }

    #[test]
    fn of_several_saves_waiting_only_the_newest_is_written() {
        let save = |id: &str| Job::SaveSession(Box::new(Session { id: id.into(), ..Session::default() }));
        let forget = |id: &str| Job::ForgetSession(id.into());
        let delete = |id: &str| Job::DeleteSession(id.into());
        // Whether the first of `jobs` is left out for what waits behind it.
        let superseded = |jobs: Vec<Job>| {
            let mut waiting = VecDeque::from(jobs);
            waiting.pop_front().is_some_and(|first| first.superseded(&waiting))
        };
        assert!(superseded(vec![save("a"), save("a")]));
        let usage = Job::LogUsage(Box::default());
        assert!(
            superseded(vec![save("a"), save("b"), usage, delete("b"), save("a")]),
            "another session's are no matter"
        );
        assert!(!superseded(vec![save("a")]), "the newest is written");
        assert!(!superseded(vec![save("a"), save("b")]));
        // What else touches the session between them is done in its place, after the save before it.
        assert!(!superseded(vec![save("a"), forget("a"), save("a")]));
        assert!(!superseded(vec![save("a"), delete("a"), save("a")]));
        let (reply, _listed) = mpsc::channel();
        assert!(!superseded(vec![save("a"), Job::ListSessions(reply), save("a")]), "a listing reads every session");
        assert!(!superseded(vec![save("a"), Job::StartUsageLog, save("a")]));
        let (written, _wait) = mpsc::channel();
        assert!(!superseded(vec![save("a"), Job::Written(written), save("a")]), "a read waits for the first");
        assert!(!superseded(vec![delete("a"), save("a")]), "only a save is ever left out");
    }

    #[test]
    fn the_writer_adds_to_a_session_it_was_told_of_and_ends_with_the_newest() {
        let dir = std::env::temp_dir().join(format!("atroxabot-writer-{}", std::process::id())).join("sessions");
        let _ = std::fs::remove_dir_all(&dir);
        let turn = |session: &mut Session, prompt: &str| {
            session.prompt(prompt, "");
            session.apply(&AgentEvent::Text(format!("Done with {prompt}.")));
        };
        let sealed = |session: &Session| {
            let file = std::fs::read(dir.join(format!("{}.json", session.id))).unwrap();
            serde_json::from_slice::<serde_json::Value>(&file).unwrap()["sealed"].as_u64()
        };
        let failed = Arc::new(Mutex::new(Vec::new()));
        let start = || {
            let failed = Arc::clone(&failed);
            Writer::start(Some(dir.clone()), move |problem| failed.lock().unwrap().push(problem))
        };
        // Saved by an earlier run of the app, and opened in this one.
        let mut session = Session::new("scout");
        turn(&mut session, "one");
        turn(&mut session, "two");
        SessionStore::at(dir.clone()).save(&session).unwrap();
        assert_eq!(sealed(&session), Some(0));
        let (mut session, kept) = SessionStore::at(dir.clone()).load_kept(&session.id).unwrap();

        // Told what the read found, the writer's first save seals what was read: it adds a turn to the
        // files, where a writer that knows nothing of them writes every entry again.
        let mut writer = start();
        writer.send(Job::AdoptSession(session.id.clone(), kept));
        turn(&mut session, "three");
        writer.send(Job::SaveSession(Box::new(session.clone())));
        drop(writer);
        assert_eq!(sealed(&session), Some(4));
        assert_eq!(SessionStore::at(dir.clone()).load(&session.id).unwrap(), session);

        // However many saves wait together, what is on disk in the end is the newest.
        let mut writer = start();
        for number in 0..50 {
            turn(&mut session, &format!("turn {number}"));
            writer.send(Job::SaveSession(Box::new(session.clone())));
        }
        writer.send(Job::ForgetSession(session.id.clone()));
        drop(writer);
        assert_eq!(SessionStore::at(dir.clone()).load(&session.id).unwrap(), session);
        writer = start();
        writer.send(Job::DeleteSession(session.id.clone()));
        drop(writer);
        assert!(std::fs::read_dir(&dir).unwrap().flatten().all(|file| file.file_name() == ".index.json"));
        assert!(failed.lock().unwrap().is_empty(), "{failed:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_writer_removes_a_projects_notes_or_all_an_agent_noted() {
        let dir = std::env::temp_dir().join(format!("atroxabot-writer-notes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (own, app) = (notes::own_path(&dir), notes::project_path(&dir, "/work/app").unwrap());
        let site = notes::project_path(&dir, "/work/site").unwrap();
        std::fs::create_dir_all(app.parent().unwrap()).unwrap();
        for file in [&own, &app, &site] {
            std::fs::write(file, "noted").unwrap();
        }
        let failed = Arc::new(Mutex::new(Vec::new()));
        let start = || {
            let failed = Arc::clone(&failed);
            Writer::start(None, move |problem| failed.lock().unwrap().push(problem))
        };
        let mut writer = start();
        writer.send(Job::ForgetNotes(dir.clone(), Some("/work/app".into())));
        drop(writer);
        assert!(!app.exists() && site.exists() && own.exists(), "only that project's");
        let mut writer = start();
        writer.send(Job::ForgetNotes(dir.clone(), None));
        // Gone already: nothing to say.
        writer.send(Job::ForgetNotes(dir.clone(), Some("/work/site".into())));
        drop(writer);
        assert!(!dir.exists(), "all the agent noted");
        assert!(failed.lock().unwrap().is_empty(), "{failed:?}");
    }

    #[test]
    fn claude_api_connections_speak_messages_anywhere() {
        let proxy = Connection {
            kind: ConnectionKind::ClaudeApi,
            base_url: "https://proxy.example/v1".into(),
            ..Connection::default()
        };
        assert!(format!("{:?}", client_for(&proxy)).contains("anthropic: true"));
        let other = Connection { kind: ConnectionKind::OpenAi, ..proxy };
        assert!(format!("{:?}", client_for(&other)).contains("anthropic: false"));
    }
}
