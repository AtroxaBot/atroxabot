//! The user's settings in `~/.atroxabot/config.json`: the connections agents
//! think through, the voice providers, and how the window looked.
//!
//! The file holds API keys, so it is written atomically and, on Unix, with
//! mode `0600`. Keys a newer version of the app added are kept as they are.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{Error, Result};
use crate::speech::Speech;

/// Name of the per-user data directory inside the home directory.
const DIR_NAME: &str = ".atroxabot";
/// Name of the configuration file inside [`DIR_NAME`].
const FILE_NAME: &str = "config.json";

/// What an agent thinks through.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConnectionKind {
    /// The Claude Code binary the user installed and signed in to, driven
    /// with the Claude Agent SDK's protocol. AtroxaBot never sees its sign-in.
    #[default]
    ClaudeAgent,
    /// Anthropic's Messages API, with an API key.
    ClaudeApi,
    /// Any OpenAI-compatible gateway (`OpenAI`, `DeepSeek`, `OpenRouter`, Ollama, ...).
    #[serde(rename = "openai")]
    OpenAi,
    /// The Codex CLI the user installed and signed in to, driven through
    /// its app server. AtroxaBot never sees its sign-in.
    Codex,
    /// The Antigravity CLI (`agy`) the user installed and signed in to,
    /// driven through `agy acp`. AtroxaBot never sees its sign-in.
    Antigravity,
    /// The Grok Build CLI (`grok`) the user installed and signed in to,
    /// driven through `grok agent stdio`. AtroxaBot never sees its sign-in.
    Grok,
}

impl ConnectionKind {
    /// Whether it runs an agent the user installed and signed in to (Claude
    /// Code, Codex, Antigravity, Grok Build), which keeps the conversation and
    /// brings its own tools, rather than an API the app runs the agent loop over.
    #[must_use]
    pub fn is_account(self) -> bool {
        matches!(self, Self::ClaudeAgent | Self::Codex | Self::Antigravity | Self::Grok)
    }

    /// Whether it is an agent driven over the Agent Client Protocol
    /// (Antigravity, Grok Build), whose accounts the app knows by what the
    /// agent says of them when asked.
    #[must_use]
    pub fn is_acp(self) -> bool {
        matches!(self, Self::Antigravity | Self::Grok)
    }

    /// Whether a person must send every message of its sessions and choose
    /// its account: nothing goes on by itself and no account is changed by
    /// itself. Google's terms ask that of Antigravity, and Grok Build is held
    /// to the same until xAI's terms say otherwise.
    #[must_use]
    pub fn is_hands_on(self) -> bool {
        self.is_acp()
    }

    /// The name menus show. "Claude Agent" is the name Anthropic's branding
    /// guidelines ask for; the product is never presented as Claude Code.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::ClaudeAgent => "Claude Agent",
            Self::ClaudeApi => "Claude API",
            Self::OpenAi => "OpenAI-compatible",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::Grok => "Grok Build",
        }
    }
}

/// One saved way to reach a model.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Connection {
    /// Stable identifier agents refer to.
    pub id: String,
    /// What it speaks.
    pub kind: ConnectionKind,
    /// Name shown in menus.
    pub name: String,
    /// API root, e.g. `https://openrouter.ai/api/v1`; unused by the account kinds ([`ConnectionKind::is_account`]).
    pub base_url: String,
    /// The API key; only ever sent to `base_url`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    /// For a Claude account: the folder Claude Code keeps this account's
    /// sign-in, settings and history in (its `CLAUDE_CONFIG_DIR`). Empty for
    /// Claude Code's own default folder, the account it already uses. For a
    /// Codex account, the same of Codex (its `CODEX_HOME`), for an
    /// Antigravity account of Antigravity (its `--gemini-dir`), and for a Grok
    /// account of Grok Build (its `GROK_HOME`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub config_dir: String,
}

impl Connection {
    /// The id of the built-in Claude Agent connection, which always exists.
    pub const CLAUDE_AGENT: &'static str = "claude-agent";

    /// The built-in connection to the user's own Claude Code installation.
    #[must_use]
    pub fn claude_agent() -> Self {
        Self {
            id: Self::CLAUDE_AGENT.to_owned(),
            kind: ConnectionKind::ClaudeAgent,
            name: "Claude".to_owned(),
            ..Self::default()
        }
    }

    /// Another Claude account, kept apart from the first: Claude Code is
    /// started for it with a configuration folder of its own under
    /// `~/.atroxabot/claude/`, which is how Anthropic documents staying
    /// signed in to several accounts at once. The user signs in to it with
    /// Claude Code itself; the app never sees that sign-in.
    ///
    /// # Errors
    /// [`Error::NoHomeDir`] if the platform reports no home directory.
    pub fn claude_account(name: &str) -> Result<Self> {
        let id = crate::session::new_id();
        let config_dir = Config::dir()?.join("claude").join(&id).display().to_string();
        Ok(Self { id, kind: ConnectionKind::ClaudeAgent, name: name.to_owned(), config_dir, ..Self::default() })
    }

    /// The Codex account the user already has: whoever `codex` is signed
    /// in as in their terminal, with Codex's own settings.
    #[must_use]
    pub fn codex(name: &str) -> Self {
        Self { id: crate::session::new_id(), kind: ConnectionKind::Codex, name: name.to_owned(), ..Self::default() }
    }

    /// Another Codex account, kept apart from the first: Codex is started
    /// for it with a home folder of its own under `~/.atroxabot/codex/`
    /// (`CODEX_HOME`), where it keeps that account's sign-in, settings and
    /// conversations. The user signs in to it with Codex itself.
    ///
    /// # Errors
    /// [`Error::NoHomeDir`] if the platform reports no home directory.
    pub fn codex_account(name: &str) -> Result<Self> {
        let id = crate::session::new_id();
        let config_dir = Config::dir()?.join("codex").join(&id).display().to_string();
        Ok(Self { id, kind: ConnectionKind::Codex, name: name.to_owned(), config_dir, ..Self::default() })
    }

    /// The Antigravity account the user already has: whoever `agy` is
    /// signed in as in their terminal, with Antigravity's own settings.
    #[must_use]
    pub fn antigravity(name: &str) -> Self {
        Self {
            id: crate::session::new_id(),
            kind: ConnectionKind::Antigravity,
            name: name.to_owned(),
            ..Self::default()
        }
    }

    /// Another Antigravity account, kept apart from the first: Antigravity
    /// is started for it with a folder of its own under
    /// `~/.atroxabot/antigravity/`, where it keeps that account's sign-in,
    /// settings and conversations. The user signs in to it with Antigravity
    /// itself.
    ///
    /// # Errors
    /// [`Error::NoHomeDir`] if the platform reports no home directory.
    pub fn antigravity_account(name: &str) -> Result<Self> {
        let id = crate::session::new_id();
        let config_dir = Config::dir()?.join("antigravity").join(&id).display().to_string();
        Ok(Self { id, kind: ConnectionKind::Antigravity, name: name.to_owned(), config_dir, ..Self::default() })
    }

    /// The Grok Build account the user already has: whoever `grok` is signed
    /// in as in their terminal, with Grok's own settings.
    #[must_use]
    pub fn grok(name: &str) -> Self {
        Self { id: crate::session::new_id(), kind: ConnectionKind::Grok, name: name.to_owned(), ..Self::default() }
    }

    /// Another Grok Build account, kept apart from the first: Grok is started
    /// for it with a home folder of its own under `~/.atroxabot/grok/`
    /// (`GROK_HOME`), where it keeps that account's sign-in, settings and
    /// sessions. The user signs in to it with Grok itself.
    ///
    /// # Errors
    /// [`Error::NoHomeDir`] if the platform reports no home directory.
    pub fn grok_account(name: &str) -> Result<Self> {
        let id = crate::session::new_id();
        let config_dir = Config::dir()?.join("grok").join(&id).display().to_string();
        Ok(Self { id, kind: ConnectionKind::Grok, name: name.to_owned(), config_dir, ..Self::default() })
    }

    /// The host of its address, for showing where an API connection goes.
    #[must_use]
    pub fn host(&self) -> &str {
        let rest = self.base_url.split_once("://").map_or(self.base_url.as_str(), |(_, rest)| rest);
        rest.split('/').next().unwrap_or_default()
    }

    /// Whether the provider says what the account has left to spend
    /// ([`crate::Client::balance`]): DeepSeek's own API does. It only reads
    /// the address, so it is cheap enough to ask on every frame.
    #[must_use]
    pub fn tells_balance(&self) -> bool {
        self.kind == ConnectionKind::OpenAi && crate::deepseek::serves(&self.base_url)
    }

    /// The page where the account's balance is topped up, of a provider
    /// that tells one.
    #[must_use]
    pub fn top_up(&self) -> Option<&'static str> {
        self.tells_balance().then_some(crate::deepseek::TOP_UP)
    }

    /// Until when the provider charges its peak price, in Unix seconds, if
    /// it does at `now`: DeepSeek's own API doubles its prices in its peak
    /// hours ([`crate::Client::price_factor`]).
    #[must_use]
    pub fn peak_until(&self, now: u64) -> Option<u64> {
        let priced = !self.kind.is_account() && crate::deepseek::serves(&self.base_url);
        priced.then(|| crate::deepseek::peak_until(now)).flatten()
    }
}

/// An MCP server agents can use tools of.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct McpServer {
    /// Its name, which tool names carry.
    pub name: String,
    /// For a local server: the command line that starts it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub command: String,
    /// For a remote server: its address.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// `NAME=value` lines: the environment of a local server, or the
    /// headers of a remote one. May hold secrets.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub vars: String,
    /// Whether agents get its tools.
    pub enabled: bool,
}

impl McpServer {
    /// The `NAME=value` pairs of [`McpServer::vars`], blank and nameless lines dropped.
    #[must_use]
    pub fn pairs(&self) -> Vec<(String, String)> {
        let pair = |line: &str| {
            let (name, value) = line.split_once('=')?;
            let name = name.trim();
            (!name.is_empty()).then(|| (name.to_owned(), value.trim().to_owned()))
        };
        self.vars.lines().filter_map(pair).collect()
    }
}

impl std::fmt::Debug for McpServer {
    // Hand-written so tokens in its variables never end up in logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpServer")
            .field("name", &self.name)
            .field("command", &self.command)
            .field("url", &self.url)
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Connection {
    // Hand-written so the key never ends up in logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("base_url", &self.base_url)
            .field("has_key", &self.api_key.is_some())
            .finish_non_exhaustive()
    }
}

/// The voice providers' keys and the devices calls use.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceSettings {
    /// The provider calls use unless an agent names another: `fish` or `elevenlabs`.
    pub provider: String,
    /// Fish Audio's API key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fish_key: Option<String>,
    /// `ElevenLabs`' API key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elevenlabs_key: Option<String>,
    /// Microphone by name; empty for the system's default.
    pub input_device: String,
    /// Speakers by name; empty for the system's default.
    pub output_device: String,
    /// Speech-to-text language hint such as `nl`; empty to detect it.
    pub language: String,
}

impl std::fmt::Debug for VoiceSettings {
    // Hand-written so the keys never end up in logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceSettings")
            .field("provider", &self.provider)
            .field("has_fish_key", &self.fish_key.is_some())
            .field("has_elevenlabs_key", &self.elevenlabs_key.is_some())
            .finish_non_exhaustive()
    }
}

/// User configuration.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Saved connections; the Claude Agent one is built in, not listed.
    pub connections: Vec<Connection>,
    /// Voice providers and devices.
    pub voice: VoiceSettings,
    /// How the user speaks to the app instead of typing.
    #[serde(skip_serializing_if = "is_default")]
    pub speech: Speech,
    /// Colour scheme key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    /// How replies show reasoning.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_view: Option<String>,
    /// The window's size and state, e.g. `1200x800 maximized`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
    /// Interface zoom in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zoom: Option<String>,
    /// The agent that was open last.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_agent: Option<String>,
    /// MCP servers agents can use.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mcp: Vec<McpServer>,
    /// Folders sessions worked in lately, newest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub recent_folders: Vec<String>,
    /// The user took the built-in Claude account (Claude Code's own sign-in) off the list.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hide_claude_agent: bool,
    /// What the user calls the built-in Claude account, if not "Claude".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claude_name: Option<String>,
    /// Whether the side panel (the session's usage and its folder's git) is open.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub panel: bool,
    /// Streamer mode: whether what is private is kept off the screen, for
    /// streaming or sharing it. Older files name it `hide_emails`.
    #[serde(alias = "hide_emails", skip_serializing_if = "std::ops::Not::not")]
    pub streamer: bool,
    /// Whether Claude accounts stop guessing, after a reply, what the user
    /// writes next (shown in the message box, taken with Tab). They guess
    /// unless this is set.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hide_suggestions: bool,
    /// Whether buttons and what needs the user keep the theme's own colour instead of taking that of the
    /// agent looked at, which they do unless this is set.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub plain_accent: bool,
    /// The agents in the order the user dragged them into, by id. One not named here (made since) comes
    /// after them, by when it was made.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub agent_order: Vec<String>,
    /// The sessions in the order the user dragged them into, by id. One
    /// not named here (started since) comes before them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub session_order: Vec<String>,
    /// What closing the window does: `background` (keep running in the tray
    /// or Dock), `minimize` or `quit`; the platform's default if unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub close: Option<String>,
    /// What happens when an account's usage limit stops a turn: `wait` (go
    /// on once it lifts), `switch` (go on with another account of the same
    /// kind that has usage left) or `stop`; `wait` if unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub out_of_limits: Option<String>,
    /// The repositories the app made worktrees in: what it tidies after
    /// their sessions are gone (see [`crate::worktree`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub worktree_repos: Vec<String>,
    /// How many days a session may go unused before its worktree, when
    /// nothing in it is uncommitted, is taken away: a number, or `never`.
    /// Three days when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree_idle: Option<String>,
    /// When the system is to say that an agent is done or needs the user.
    #[serde(skip_serializing_if = "is_default")]
    pub notifications: Notifications,
    /// Whether the computer is kept from going to sleep while an agent works. It is not unless this is set.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub keep_awake: bool,
    /// How many of the computer's cores what agents run leaves to other programs; none unless this is set.
    #[serde(skip_serializing_if = "is_default")]
    pub cores_free: u32,
    /// How many sessions an agent's lead has at work at once; three when unset (see [`crate::lead`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lead_at_once: Option<u32>,
    /// Settings a newer version wrote, kept as they are.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// When the app has the system say, while the user looks elsewhere, that an
/// agent is done or needs them. Everything is on unless it is turned off
/// here, so that a file without it means the defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Notifications {
    /// No notification of the system is shown.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
    /// When one is shown: `away` (the app's window is not in front), `hidden`
    /// (it is hidden or minimised) or `always`; `away` if unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    /// The kinds of news nothing is said of: `finished`, `approval`,
    /// `question`, `failed` or `limit`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub quiet: Vec<String>,
    /// The shortest turn, in seconds, whose end is worth saying; 0 for any.
    #[serde(skip_serializing_if = "is_default")]
    pub longer_than: u32,
    /// What was said or asked is left out: a notification names only who, and what kind of news.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hide_text: bool,
    /// A notification makes no sound.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub silent: bool,
    /// The app's button in the taskbar (its Dock icon) does not ask for attention.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_flash: bool,
}

impl Notifications {
    /// Whether news of the kind `kind` is said at all.
    #[must_use]
    pub fn says(&self, kind: &str) -> bool {
        !self.quiet.iter().any(|quiet| quiet == kind)
    }

    /// Has news of the kind `kind` said or not from now on.
    pub fn say(&mut self, kind: &str, said: bool) {
        self.quiet.retain(|quiet| quiet != kind);
        if !said {
            self.quiet.push(kind.to_owned());
        }
    }
}

/// Whether `value` says nothing beyond its default: such a field is left out of the file.
pub(crate) fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

impl Config {
    /// Returns `~/.atroxabot`, the directory holding all local app data.
    ///
    /// # Errors
    /// [`Error::NoHomeDir`] if the platform reports no home directory.
    pub fn dir() -> Result<PathBuf> {
        std::env::home_dir()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|home| home.join(DIR_NAME))
            .ok_or(Error::NoHomeDir)
    }

    /// Loads the configuration, returning defaults if the file does not exist.
    ///
    /// # Errors
    /// I/O failures other than "not found", or a malformed file.
    pub fn load() -> Result<Self> {
        Self::load_from(&Self::dir()?.join(FILE_NAME))
    }

    /// Loads the configuration from an explicit path.
    ///
    /// # Errors
    /// See [`Config::load`].
    pub fn load_from(path: &Path) -> Result<Self> {
        match fs::read(path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Writes the configuration atomically to `~/.atroxabot/config.json`.
    ///
    /// # Errors
    /// Any I/O failure while creating the directory or writing the file.
    pub fn save(&self) -> Result<()> {
        self.save_to(&Self::dir()?.join(FILE_NAME))
    }

    /// Writes the configuration atomically to an explicit path.
    ///
    /// # Errors
    /// See [`Config::save`].
    pub fn save_to(&self, path: &Path) -> Result<()> {
        write_private(path, &serde_json::to_vec_pretty(self)?)
    }

    /// The connection with `id`: a saved one, or the built-in Claude Agent
    /// (unless the user took it off the list).
    #[must_use]
    pub fn connection(&self, id: &str) -> Option<Connection> {
        if id == Connection::CLAUDE_AGENT {
            return (!self.hide_claude_agent).then(|| self.built_in());
        }
        self.connections.iter().find(|c| c.id == id).cloned()
    }

    /// The built-in Claude account, under the name the user gave it.
    fn built_in(&self) -> Connection {
        let mut account = Connection::claude_agent();
        if let Some(name) = self.claude_name.as_deref().map(str::trim).filter(|name| !name.is_empty()) {
            name.clone_into(&mut account.name);
        }
        account
    }

    /// Calls the connection `id` (a saved one, or the built-in Claude
    /// account) `name` from now on. An empty name changes nothing.
    pub fn rename_connection(&mut self, id: &str, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        if id == Connection::CLAUDE_AGENT {
            self.claude_name = Some(name.to_owned());
        } else if let Some(connection) = self.connections.iter_mut().find(|c| c.id == id) {
            name.clone_into(&mut connection.name);
        }
    }

    /// Remembers that a session worked in `folder`: it moves to the front
    /// of the recent folders, of which a handful are kept.
    pub fn use_folder(&mut self, folder: &str) {
        self.recent_folders.retain(|recent| recent != folder);
        self.recent_folders.insert(0, folder.to_owned());
        self.recent_folders.truncate(8);
    }

    /// How many seconds a session may go unused before its clean worktree
    /// is taken away; `None` to keep it for as long as the session is there.
    #[must_use]
    pub fn worktree_idle_seconds(&self) -> Option<u64> {
        const DAY: u64 = 86_400;
        match self.worktree_idle.as_deref().map(str::trim) {
            Some("never") => None,
            Some(days) => Some(days.parse::<u64>().map_or(3, |days| days.clamp(1, 3650)) * DAY),
            None => Some(3 * DAY),
        }
    }

    /// Every connection an agent can use, the built-in one (if the user kept it) first.
    #[must_use]
    pub fn all_connections(&self) -> Vec<Connection> {
        let built_in = (!self.hide_claude_agent).then(|| self.built_in());
        built_in.into_iter().chain(self.connections.iter().cloned()).collect()
    }
}

/// Atomically replaces `path` with `bytes`, readable only by the user.
///
/// Writes a sibling temporary file and renames it over the original, so a
/// crash mid-write never leaves a truncated file behind. The temporary name
/// is unique to this process and write, so two writers never share one. On
/// Unix the file is created `0600` inside a `0700` directory, which is synced
/// after the rename; on Windows the profile ACLs apply.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent();
    if let Some(dir) = dir {
        create_private_dir(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}-{}.tmp", std::process::id(), WRITES.fetch_add(1, Ordering::Relaxed)));
    let tmp = PathBuf::from(tmp);
    let written = private_file(&tmp).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    });
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    #[cfg(unix)]
    if let Some(dir) = dir {
        // Makes the rename itself durable; best effort, the data is safe.
        let _ = fs::File::open(dir).and_then(|d| d.sync_all());
    }
    Ok(())
}

/// Takes the lock named `name` in `~/.atroxabot/` that keeps a second copy of
/// the app off the same data: `Ok(None)` when another process holds it.
/// The lock lasts while the returned file is open, and the OS releases it
/// when the process ends, so a crash never leaves it stuck.
///
/// # Errors
/// No home directory, or the lock file cannot be opened.
pub fn lock_instance(name: &str) -> Result<Option<fs::File>> {
    let dir = Config::dir()?;
    create_private_dir(&dir)?;
    let file = fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join(name))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

#[cfg(unix)]
pub(crate) fn create_private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn create_private_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    Ok(())
}

#[cfg(unix)]
fn private_file(path: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
}

#[cfg(not(unix))]
fn private_file(path: &Path) -> std::io::Result<fs::File> {
    fs::OpenOptions::new().write(true).create_new(true).open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_provider_that_tells_its_balance_is_known_by_its_address() {
        let at = |kind, address: &str| Connection { kind, base_url: address.into(), ..Connection::default() };
        let deepseek = at(ConnectionKind::OpenAi, "https://api.deepseek.com/v1");
        assert!(deepseek.tells_balance());
        assert_eq!(deepseek.top_up(), Some("https://platform.deepseek.com/top_up"));
        // Friday 1 March 2024 at 02:00 UTC is a peak hour, which ends at four; noon is none.
        let friday = 1_709_251_200;
        assert_eq!(deepseek.peak_until(friday + 2 * 3_600), Some(friday + 4 * 3_600));
        assert_eq!(deepseek.peak_until(friday + 12 * 3_600), None);
        for other in [
            at(ConnectionKind::OpenAi, "https://openrouter.ai/api/v1"),
            at(ConnectionKind::OpenAi, "https://api.deepseek.com.evil.example/v1"),
            at(ConnectionKind::ClaudeAgent, "https://api.deepseek.com"),
        ] {
            assert!(!other.tells_balance() && other.top_up().is_none(), "{}", other.base_url);
            assert_eq!(other.peak_until(friday + 2 * 3_600), None, "{}", other.base_url);
        }
    }

    #[test]
    fn round_trips_and_keeps_unknown_keys() {
        let text = r#"{"connections":[{"id":"a","kind":"openai","name":"OpenRouter","base_url":"https://openrouter.ai/api/v1","api_key":"sk-or"}],"theme":"black","future":{"x":1}}"#;
        let config: Config = serde_json::from_str(text).unwrap();
        assert_eq!(config.connections[0].kind, ConnectionKind::OpenAi);
        assert_eq!(config.extra["future"]["x"], 1);
        let again: Config = serde_json::from_slice(&serde_json::to_vec(&config).unwrap()).unwrap();
        assert_eq!(again, config);
        assert_eq!(config.connection("claude-agent").unwrap().kind, ConnectionKind::ClaudeAgent);
        assert_eq!(config.all_connections().len(), 2);
        assert_eq!(config.connections[0].host(), "openrouter.ai");

        let mut config = Config::default();
        for folder in ["a", "b", "a"] {
            config.use_folder(folder);
        }
        assert_eq!(config.recent_folders, ["a", "b"], "newest first, once each");
        let idle = |setting: Option<&str>| {
            Config { worktree_idle: setting.map(str::to_owned), ..Config::default() }.worktree_idle_seconds()
        };
        assert_eq!(
            [idle(None), idle(Some("7")), idle(Some("never")), idle(Some("soon")), idle(Some("0"))],
            [Some(259_200), Some(604_800), None, Some(259_200), Some(86_400)]
        );
        let server = McpServer { vars: "TOKEN = s3cret\n\n=x\nplain\nA=b=c".into(), ..McpServer::default() };
        assert_eq!(server.pairs(), [("TOKEN".to_owned(), "s3cret".to_owned()), ("A".to_owned(), "b=c".to_owned())]);
        assert!(!format!("{server:?}").contains("s3cret"));
    }

    #[test]
    fn notifications_are_on_until_turned_off_and_leave_no_trace_while_they_are() {
        let mut config = Config::default();
        let written = serde_json::to_string(&config).unwrap();
        assert!(!written.contains("notifications") && !written.contains("keep_awake"), "{written}");
        assert!(!written.contains("cores_free"), "{written}");
        assert!(!config.notifications.off && config.notifications.says("finished") && !config.keep_awake);
        // One kind of news turned off, and on again.
        config.notifications.say("finished", false);
        config.notifications.say("finished", false);
        assert_eq!(config.notifications.quiet, ["finished"]);
        assert!(!config.notifications.says("finished") && config.notifications.says("approval"));
        (config.notifications.longer_than, config.notifications.silent, config.keep_awake) = (30, true, true);
        config.cores_free = 2;
        let read: Config = serde_json::from_str(&serde_json::to_string(&config).unwrap()).unwrap();
        assert_eq!((&read.notifications, read.keep_awake, read.cores_free), (&config.notifications, true, 2));
        config.notifications.say("finished", true);
        assert!(config.notifications.says("finished") && config.notifications.quiet.is_empty());
        // A file from before them, or with nonsense in them, still loads.
        let odd: Config = serde_json::from_str(r#"{"notifications":{"when":"sometimes","quiet":["x"]}}"#).unwrap();
        assert!(odd.notifications.says("finished") && !odd.notifications.off);
    }

    #[test]
    fn streamer_mode_is_on_for_who_hid_email_addresses() {
        let read = |text: &str| serde_json::from_str::<Config>(text).unwrap();
        assert!(read(r#"{"hide_emails":true}"#).streamer && read(r#"{"streamer":true}"#).streamer);
        assert!(!read("{}").streamer);
        let written = serde_json::to_string(&read(r#"{"hide_emails":true}"#)).unwrap();
        assert!(written.contains(r#""streamer":true"#) && !written.contains("hide_emails"), "{written}");
    }

    #[test]
    fn providers_are_renamed_the_built_in_one_too() {
        let mut config = Config::default();
        config.connections.push(Connection { id: "or".into(), name: "OpenRouter".into(), ..Connection::default() });
        config.rename_connection(Connection::CLAUDE_AGENT, " Personal ");
        config.rename_connection("or", "Router");
        config.rename_connection("or", "   ");
        config.rename_connection("gone", "Nobody");
        let names: Vec<String> = config.all_connections().into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["Personal", "Router"]);
        assert_eq!(config.connection(Connection::CLAUDE_AGENT).map(|c| c.name).as_deref(), Some("Personal"));
        assert_eq!(Config::default().all_connections()[0].name, "Claude");
        // Taken off the list, the built-in account is no provider any more.
        config.hide_claude_agent = true;
        assert_eq!(config.all_connections().len(), 1);
        assert!(config.connection(Connection::CLAUDE_AGENT).is_none() && config.connection("or").is_some());
    }

    #[test]
    fn keys_never_show_in_debug_output() {
        let config = Config {
            connections: vec![Connection { api_key: Some("k3y".into()), ..Connection::default() }],
            voice: VoiceSettings { fish_key: Some("f1sh".into()), ..VoiceSettings::default() },
            ..Config::default()
        };
        let debug = format!("{config:?}");
        assert!(!debug.contains("k3y") && !debug.contains("f1sh"));
    }

    #[test]
    fn saves_atomically() {
        let dir = std::env::temp_dir().join(format!("atroxabot-config-{}", std::process::id()));
        let path = dir.join("config.json");
        let config = Config { theme: Some("white".into()), ..Config::default() };
        config.save_to(&path).unwrap();
        assert_eq!(Config::load_from(&path).unwrap(), config);
        assert_eq!(Config::load_from(&dir.join("missing.json")).unwrap(), Config::default());
        fs::remove_dir_all(dir).unwrap();
    }
}
