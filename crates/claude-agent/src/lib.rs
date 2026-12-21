//! A Rust port of the Claude Agent SDK's transport and control protocol.
//!
//! [`Session::connect`] starts the Claude Code binary the user has installed, exactly as published, and talks to it
//! over newline-delimited JSON on its standard input and output (`--input-format stream-json --output-format
//! stream-json`). Everything the binary says arrives as an [`Event`] on a reader thread; the [`Session`] handle
//! sends user messages, interrupts and permission decisions.
//!
//! The crate never touches authentication: the binary inherits the parent environment (minus what a Claude Code
//! session the caller was started from hands on, its label among them, so the binary labels itself; plus
//! [`Options::env`]) and signs in however the user set it up.
//!
//! Blocking I/O and std threads only; the dependencies are `serde_json` and `atroxabot-cli` (what the
//! transports of the installed CLIs share).

mod cli;
mod host;
mod parse;
mod session;

use std::fmt;
use std::path::PathBuf;

pub use cli::{cli_version, find_cli};
pub use host::{HostCall, HostTool, HostTools};
pub use serde_json::Value;
pub use session::{Decision, Session, info, mcp_servers, plan_usage};

/// What the binary is told in `initialize`, beside the fields every session sends: what this caller does.
pub(crate) fn initialize_request(options: &Options) -> Value {
    let mut request = serde_json::json!({"subtype": "initialize", "hooks": null});
    if options.forward_subagent_text {
        request["forwardSubagentText"] = true.into();
    }
    if options.stop_tasks {
        request["perTaskStopAffordance"] = true.into();
    }
    if let Some(host) = &options.host {
        request["sdkMcpServers"] = serde_json::json!([host.server]);
    }
    request
}

/// How to launch the Claude Code binary. `Options::default()` is a plain session in the current directory.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Working directory of the session; `None` inherits the parent's.
    pub cwd: Option<PathBuf>,
    /// The system prompt.
    pub system_prompt: SystemPrompt,
    /// Model alias or full name (`--model`).
    pub model: Option<String>,
    /// Effort level (`--effort`): `low`, `medium`, `high`, `xhigh` or `max`.
    pub effort: Option<String>,
    /// Starting permission mode (`--permission-mode`).
    pub permission_mode: Option<PermissionMode>,
    /// Tool rules to allow without asking (`--allowedTools`).
    pub allowed_tools: Vec<String>,
    /// Session id (or name) to resume (`--resume`).
    pub resume: Option<String>,
    /// Resume into a conversation of its own (`--fork-session`): the binary copies the one of
    /// [`Options::resume`] under a new id, which its [`Init`] says, and leaves that one as it is. Nothing
    /// without a conversation to resume.
    pub fork_session: bool,
    /// Resume only up to and including the message with this `uuid` (`--resume-session-at`), as an
    /// [`Event::Assistant`] said it. Nothing without a conversation to resume.
    pub resume_at: Option<String>,
    /// Maximum agentic turns per user message (`--max-turns`).
    pub max_turns: Option<u32>,
    /// Extra directories tools may access (`--add-dir`).
    pub add_dirs: Vec<PathBuf>,
    /// Plugins to load for this session only, each a folder (`--plugin-dir`).
    pub plugin_dirs: Vec<PathBuf>,
    /// MCP servers as JSON text or a path to a JSON file (`--mcp-config`).
    pub mcp_config: Option<String>,
    /// Use only the servers from [`Options::mcp_config`] (`--strict-mcp-config`).
    pub strict_mcp_config: bool,
    /// Stream the reply as [`Event::TextDelta`] / [`Event::ThinkingDelta`] (`--include-partial-messages`).
    pub include_partial_messages: bool,
    /// After each turn, have the binary guess what the user will write next (`--prompt-suggestions`): it
    /// arrives as an [`Event::PromptSuggestion`]. Each guess is a small request of its own on the account,
    /// mostly read from the prompt cache; the binary skips it when it would cost more (early in a session,
    /// a cold cache, an account near its limit or on extra usage) and when its guesses go unused.
    pub prompt_suggestions: bool,
    /// Route permission prompts to this process (`--permission-prompt-tool stdio`): each arrives as an
    /// [`Event::Permission`] and waits for [`Session::respond`].
    pub ask_permissions: bool,
    /// Pass on what an MCP server asks the user (`elicitation`): each arrives as an [`Event::Elicitation`] and
    /// waits for [`Session::answer`]. Without it every such request is declined, as the official SDK does
    /// when it has no `onElicitation`.
    pub answer_elicitations: bool,
    /// Forward what subagents write and think, not only their tool calls (`forwardSubagentText`, said in
    /// `initialize`): it arrives as [`Event::Assistant`] with `parent_tool_use_id` set. Nothing more is
    /// asked of the model; the binary only passes on what it already has.
    pub forward_subagent_text: bool,
    /// Say that the caller stops tasks one at a time with [`Session::stop_task`] (`perTaskStopAffordance`,
    /// said in `initialize`). [`Session::interrupt`] then ends only the turn, and subagents and commands
    /// running in the background go on; without it the binary stops them all with the turn.
    pub stop_tasks: bool,
    /// Tools the caller itself answers (`sdkMcpServers`, said in `initialize`): each call arrives as an
    /// [`Event::HostCall`] and waits for [`Session::host_answer`]. Name them in [`Options::allowed_tools`]
    /// too, or the binary asks whether each may run.
    pub host: Option<HostTools>,
    /// Environment variables added to the inherited environment.
    pub env: Vec<(String, String)>,
    /// Further flags, without the leading `--`, each with an optional value. `bare` is refused: it disables
    /// subscription sign-in.
    pub extra_args: Vec<(String, Option<String>)>,
}

/// Which system prompt the session runs with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SystemPrompt {
    /// Claude Code's own system prompt (no flag).
    #[default]
    Preset,
    /// This text instead of Claude Code's system prompt (`--system-prompt`).
    Custom(String),
}

/// How the binary decides whether a tool may run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PermissionMode {
    /// Ask for anything not already allowed.
    Default,
    /// Accept file edits without asking.
    AcceptEdits,
    /// Skip every permission check.
    BypassPermissions,
    /// Never ask: deny whatever is not already allowed.
    DontAsk,
    /// Let a classifier approve or deny.
    Auto,
}

impl PermissionMode {
    /// The Claude Code binary's spelling of the mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::AcceptEdits => "acceptEdits",
            Self::BypassPermissions => "bypassPermissions",
            Self::DontAsk => "dontAsk",
            Self::Auto => "auto",
        }
    }
}

/// What the binary says about itself in answer to `initialize`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Info {
    /// The models it offers, its default first.
    pub models: Vec<ModelInfo>,
    /// The account it is signed in to; empty fields when it is not.
    pub account: Account,
    /// The binary's version.
    pub version: String,
    /// The slash commands and skills a message can start with, as `/name`.
    pub commands: Vec<SlashCommand>,
}

/// A slash command or skill the binary offers: sending `/name arguments` as a message runs it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SlashCommand {
    /// Its name, without the slash.
    pub name: String,
    /// What it does.
    pub description: String,
}

/// Where the account's plan limits stand, from a `rate_limit_event`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RateLimit {
    /// `allowed`, `allowed_warning` or `rejected`.
    pub status: String,
    /// The window that decides right now, e.g. `five_hour`.
    pub kind: String,
    /// When that window resets, in Unix seconds; 0 when not said.
    pub resets_at: u64,
    /// Every window the binary reports, by name.
    pub windows: Vec<RateWindow>,
}

/// One window of a plan's limits.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RateWindow {
    /// Its name: `five_hour`, `seven_day`, ...
    pub name: String,
    /// How much of it is used, `0..=1`.
    pub utilization: f64,
    /// When it resets, in Unix seconds; 0 when not said.
    pub resets_at: u64,
    /// `allowed`, `allowed_warning` or `rejected`; empty when not said (a [`PlanUsage`] never says).
    pub status: String,
}

/// The account's plan usage as Claude Code's `/usage` shows it, from [`Session::plan_usage`] or [`plan_usage`].
/// Claude Code fetches it from Anthropic itself, with its own sign-in. Anthropic calls the request experimental
/// and says its shape may change: whatever is missing or mistyped is left out.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlanUsage {
    /// The claude.ai plan (`pro`, `max`, `team`, `enterprise`); empty for an API key or a cloud provider.
    pub subscription: String,
    /// Whether plan limits apply to how the binary signs in: not for an API key, Bedrock or Vertex.
    pub available: bool,
    /// Where the plan's limits stand; `None` when they do not apply, or Claude Code could not get them (its
    /// usage endpoint did not answer and it kept nothing recent).
    pub limits: Option<PlanLimits>,
}

/// Where a plan's limits stand, from a [`PlanUsage`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlanLimits {
    /// The windows of the whole plan, by Claude Code's names for them: `five_hour`, `seven_day`, and where the
    /// plan has them `seven_day_opus`, `seven_day_sonnet` and `seven_day_oauth_apps`. A window without a
    /// number is left out.
    pub windows: Vec<RateWindow>,
    /// The weekly windows of single models (`model_scoped`), each named as Anthropic labels its model
    /// (`Fable`). `None` when nothing is known of them: Claude Code answered from what it kept rather than
    /// asking. Empty when the account has none.
    pub models: Option<Vec<RateWindow>>,
}

/// How a subagent is doing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TaskState {
    /// It was started.
    #[default]
    Started,
    /// It moved on: another tool call.
    Running,
    /// It finished.
    Completed,
    /// It failed.
    Failed,
    /// It was stopped.
    Stopped,
}

/// News of a subagent, from `system`/`task_started`, `task_progress` and `task_notification`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Task {
    /// The tool call that started it, matching a [`Block::ToolUse`] and the `parent_tool_use_id` of its messages.
    pub tool_use_id: String,
    /// The binary's own id of the task, which [`Session::stop_task`] takes; empty when not said.
    pub task_id: String,
    /// How it is doing.
    pub state: TaskState,
    /// What it was started for, or (while running) what it is doing now.
    pub description: String,
    /// What sort of task it is, from `task_started` only: `local_agent` (a subagent), but also
    /// `local_bash` (a command sent to the background), `monitor_mcp` and others that are no subagent.
    pub task_type: String,
    /// A subagent started it (a command it sent to the background, say), from `task_started` only: its end
    /// is the subagent's news, not the session's.
    pub owned_by_subagent: bool,
    /// Tool calls it made so far.
    pub tool_uses: u64,
    /// Tokens it used so far.
    pub total_tokens: u64,
    /// How long it has run.
    pub duration_ms: u64,
    /// Its final words, once it ended.
    pub summary: String,
}

/// A task that runs in the background, as [`Event::BackgroundTasks`] lists it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BackgroundTask {
    /// The binary's own id of the task: the `task_id` of its [`Task`] news, kept when a subagent is resumed.
    pub task_id: String,
    /// What sort of task it is: `local_agent` (a subagent), `local_bash` (a command) and others.
    pub task_type: String,
    /// What it was started for.
    pub description: String,
    /// Housekeeping that is no activity of the agent's (a watcher it did not ask for): not to be shown as work.
    pub ambient: bool,
}

/// A model the binary offers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelInfo {
    /// What `--model` takes: an alias (`default`, `opus`) or a full name.
    pub value: String,
    /// The model the alias stands for now, e.g. `claude-opus-5-5`.
    pub resolved: String,
    /// Its short name, e.g. `Opus`.
    pub display_name: String,
    /// One line on it, e.g. `Opus 5.5 · Best for everyday, complex tasks`.
    pub description: String,
    /// The effort levels it takes, weakest first; empty when it takes none.
    pub efforts: Vec<String>,
}

/// The account the binary is signed in to. This is what the binary reports about itself; this crate never
/// reads its credentials.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Account {
    /// The account's email address; empty when not signed in.
    pub email: String,
    /// The plan, e.g. `Claude Max`.
    pub subscription: String,
}

/// Something the Claude Code binary reported. Delivered to the callback given to [`Session::connect`].
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The binary's answer to `initialize`, right after connect and before any message: the models it offers
    /// and the account it is signed in to.
    Ready(Info),
    /// `system`/`init`: the session's settings. Arrives once the first user message is being processed, not at
    /// connect, and may be repeated on later turns.
    Init(Init),
    /// Streamed text of the reply (needs [`Options::include_partial_messages`]).
    TextDelta {
        /// The new text.
        text: String,
        /// Set when the text comes from a subagent: the id of the tool call that started it.
        parent_tool_use_id: Option<String>,
    },
    /// Streamed thinking (needs [`Options::include_partial_messages`]). The text is empty when the model's
    /// thinking is not displayed.
    ThinkingDelta {
        /// The new thinking text.
        text: String,
        /// Set when the thinking comes from a subagent: the id of the tool call that started it.
        parent_tool_use_id: Option<String>,
    },
    /// The model began a message (`message_start`; needs [`Options::include_partial_messages`]). The earliest
    /// sign of a reply, also of a turn the binary starts by itself (when a task sent to the background ends).
    MessageStart {
        /// The message's id, which every [`Event::Assistant`] that is a piece of it repeats.
        id: String,
        /// The model that writes it.
        model: String,
        /// Token counts of the message as it starts: its prompt, and next to nothing written yet.
        usage: Usage,
        /// Set inside a subagent: the id of the tool call that started it.
        parent_tool_use_id: Option<String>,
    },
    /// The model ended the message it was writing (`message_delta`; needs
    /// [`Options::include_partial_messages`]): the message that last started for the same
    /// `parent_tool_use_id`.
    MessageDelta {
        /// Token counts of the message by its end. What it does not say again is 0 here.
        usage: Usage,
        /// Set inside a subagent: the id of the tool call that started it.
        parent_tool_use_id: Option<String>,
    },
    /// The model began thinking (a thinking block's `content_block_start`). Summarised thinking arrives only once
    /// the block is complete, so until then this is all there is to show.
    ThinkingStarted {
        /// Set inside a subagent: the id of the tool call that started it.
        parent_tool_use_id: Option<String>,
    },
    /// The answer to [`Session::mcp_status`]: the session's MCP servers and how each is doing.
    McpStatus(Vec<McpServerStatus>),
    /// The answer to [`Session::context_usage`]: what the context window holds.
    ContextUsage(ContextUsage),
    /// The answer to [`Session::plan_usage`]: where the account's plan limits stand.
    PlanUsage(PlanUsage),
    /// A complete piece of an assistant message. The binary sends one of these per content block, each repeating
    /// the message's `id` and `usage`: count a message once, or add up [`TurnResult::usage`] rather than these.
    Assistant {
        /// The message's id: the same for every piece of one message. Empty when the binary says none.
        id: String,
        /// This piece's own id in the binary's record of the conversation: what
        /// [`Options::resume_at`] takes to resume up to here. Empty when the binary says none.
        uuid: String,
        /// The message's content.
        blocks: Vec<Block>,
        /// The model that wrote it.
        model: String,
        /// Set when a subagent wrote it: the id of the tool call that started it.
        parent_tool_use_id: Option<String>,
        /// Token counts of this message.
        usage: Usage,
        /// Set when the message stands in for an API failure, e.g. `rate_limit` or `authentication_failed`.
        error: Option<String>,
    },
    /// A user-role message echoed by the binary: tool results and subagent prompts, and (with
    /// `--replay-user-messages`) the caller's own messages at the moment a turn takes them in.
    User {
        /// The message's content.
        blocks: Vec<Block>,
        /// Set inside a subagent: the id of the tool call that started it.
        parent_tool_use_id: Option<String>,
        /// The message's id: for a replayed message, the `uuid` it was sent with.
        uuid: String,
        /// Whether this is one of the caller's messages, replayed (`isReplay`).
        replay: bool,
    },
    /// The model called one of the caller's own tools ([`Options::host`]). Answer with
    /// [`Session::host_answer`].
    HostCall(HostCall),
    /// The binary asks whether a tool may run (`can_use_tool`). Answer with [`Session::respond`].
    Permission(PermissionRequest),
    /// The binary withdrew a pending [`Event::Permission`] or [`Event::Elicitation`]; it can no longer be
    /// answered.
    PermissionCancelled {
        /// The withdrawn request.
        request_id: String,
    },
    /// A turn ended.
    Result(TurnResult),
    /// `system`/`api_retry`: an API call failed and will be retried.
    Retry {
        /// Which attempt failed, counting from 1.
        attempt: u64,
        /// How many attempts will be made.
        max_retries: u64,
        /// Wait before the next attempt.
        delay_ms: u64,
        /// What went wrong, e.g. `rate_limit (HTTP 429)`.
        error: String,
    },
    /// `rate_limit_event`: where the account's plan limits stand. Sent when they change.
    RateLimit(RateLimit),
    /// `prompt_suggestion`: what the user may write next (needs [`Options::prompt_suggestions`]). Arrives a
    /// moment after a turn's [`Event::Result`], and not after every turn.
    PromptSuggestion(String),
    /// A subagent started, moved on or ended.
    Task(Task),
    /// `system`/`background_tasks_changed`: every task that runs in the background now (subagents sent there
    /// or resumed, commands, monitors), replacing what was said before. Sent whenever one joins or leaves,
    /// and never at start: a process that has not sent it runs none that it would have said. Older binaries
    /// never send it.
    BackgroundTasks(Vec<BackgroundTask>),
    /// `system`/`status`: what the binary is busy with besides the model (`compacting`), `None` once it is done.
    Status(Option<String>),
    /// `system`/`session_state_changed`: the binary is `running` a turn (one it started by itself too, when a
    /// task sent to the background ended), is `idle`, or waits on the caller (`requires_action`). Sent because
    /// [`Session::connect`] asks for it, as the official SDK does.
    SessionState(String),
    /// `system`/`compact_boundary`: the conversation was summarised to make room.
    Compacted {
        /// The context's size before, in tokens.
        pre_tokens: u64,
        /// Its size after; 0 when not said.
        post_tokens: u64,
    },
    /// An MCP server asks the user something (`elicitation`; needs [`Options::answer_elicitations`]). Answer
    /// with [`Session::answer`].
    Elicitation(Elicitation),
    /// `system`/`model_refusal_fallback`: the model declined a request and it was answered again by another.
    RefusalFallback {
        /// The model that declined, e.g. `claude-opus-5-5`.
        original_model: String,
        /// The model that answered instead.
        fallback_model: String,
        /// Whether the session goes on with `fallback_model` (the main conversation fell back), rather than
        /// only a subagent's or a side question's answer coming from it.
        whole_session: bool,
    },
    /// `system`/`model_refusal_no_fallback`: the model declined a request and no other answered it.
    Refused {
        /// The model that declined.
        model: String,
    },
    /// `system`/`permission_denied`: a tool call was not run, whoever decided so (a rule, the permission
    /// mode, auto mode's classifier, the caller).
    PermissionDenied {
        /// The call, matching a [`Block::ToolUse`].
        tool_use_id: String,
        /// The tool.
        tool_name: String,
        /// Why, when the binary says.
        reason: Option<String>,
    },
    /// The slash commands and skills a message can start with changed (`system`/`commands_changed`): the
    /// whole list as it is now.
    Commands(Vec<SlashCommand>),
    /// `system`/`session_writes_lost`: the binary could not save some of what it writes (the disk is full).
    WritesLost {
        /// Why: `ENOSPC` (the disk is full), `EDQUOT` (the quota is used up) or another code.
        error_code: String,
        /// Lines of the session's transcript were lost: resuming it may miss part of the conversation.
        transcript: bool,
    },
    /// Any other message: other `system` subtypes (hook events, ...), stream events that are not text or thinking
    /// deltas (`kind` is `stream_event`, `subtype` the event's type), answers to control requests this crate
    /// does not model (`kind` is `control_response`, `subtype` `success`; a bare acknowledgement is not
    /// reported), and top-level types this crate does not model.
    Other {
        /// The message's `type`.
        kind: String,
        /// The message's `subtype`, or empty.
        subtype: String,
        /// The whole message.
        raw: Value,
    },
    /// A control request of ours failed, or a line could not be parsed or was too long.
    Error(String),
    /// The process ended; nothing follows.
    Closed {
        /// The exit code; `None` when a signal ended the process.
        exit_code: Option<i32>,
        /// Set for a non-zero exit or a broken pipe.
        error: Option<String>,
    },
}

/// An MCP server of a session and how it is doing, from [`Session::mcp_status`]. A Claude account's claude.ai
/// connectors are among them (`source` `claudeai`, names starting `claude.ai `).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpServerStatus {
    /// Its name.
    pub name: String,
    /// `connected`, `pending`, `needs-auth`, `failed` or `disabled`.
    pub status: String,
    /// Where it is configured: `claudeai`, `user`, `project`, `local`, `dynamic` (`--mcp-config`) and others.
    pub source: String,
    /// Why it failed, when it did.
    pub error: String,
    /// How many tools it offers.
    pub tools: usize,
}

/// What the context window holds, as Claude Code's `/context` shows it, from [`Session::context_usage`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContextUsage {
    /// What it holds, by kind, in Claude Code's order.
    pub categories: Vec<ContextCategory>,
    /// What some of the categories are made of, in Claude Code's order: each skill it lists to the
    /// model, each memory file, each MCP tool in the context, and the kinds of messages.
    pub details: Vec<ContextDetail>,
}

/// One thing a [`ContextCategory`] holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContextDetail {
    /// The [`ContextCategory::id`] it is part of: `skills`, `memory_files`, `mcp_tools` or `messages`.
    pub category: String,
    /// What it is: a skill's name, a memory file's path, an MCP tool's server, or a kind of message
    /// (`tool_calls`, `tool_results`, `attachments`, `assistant`, `user`).
    pub name: String,
    /// The tokens it takes.
    pub tokens: u64,
}

/// One kind of thing the context window holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContextCategory {
    /// Claude Code's key for it: `system_prompt`, `system_tools`, `mcp_tools`, `mcp_instructions`,
    /// `memory_files`, `skills`, `messages`, `free_space` and others.
    pub id: String,
    /// Its name as Claude Code shows it ("System prompt", "MCP tools", …).
    pub name: String,
    /// The tokens it takes.
    pub tokens: u64,
    /// `used` (in the context), `deferred` (tools loaded only when searched for, not in it), `buffer`
    /// (kept free for summarising) or `free`.
    pub kind: String,
}

/// The session's settings, from `system`/`init`.
#[derive(Debug, Clone, PartialEq)]
pub struct Init {
    /// The session id; pass it as [`Options::resume`] to continue the conversation later.
    pub session_id: String,
    /// The model in use.
    pub model: String,
    /// The session's working directory.
    pub cwd: String,
    /// Names of the available tools.
    pub tools: Vec<String>,
    /// MCP servers as `(name, status)`.
    pub mcp_servers: Vec<(String, String)>,
    /// The permission mode, in the binary's spelling.
    pub permission_mode: String,
    /// Where the binary says its API credential came from (`apiKeySource`); `none` for a claude.ai sign-in.
    pub api_key_source: String,
    /// The binary's version.
    pub claude_code_version: String,
    /// The whole message.
    pub raw: Value,
}

/// A request to run a tool, from `can_use_tool`.
#[derive(Debug, Clone, PartialEq)]
pub struct PermissionRequest {
    /// Identifies the request to [`Session::respond`].
    pub request_id: String,
    /// The tool to run.
    pub tool_name: String,
    /// The tool's input.
    pub input: Value,
    /// The tool call's id, matching a [`Block::ToolUse`].
    pub tool_use_id: Option<String>,
    /// A full prompt sentence, e.g. "Claude wants to read foo.txt".
    pub title: Option<String>,
    /// A short name for the tool action.
    pub display_name: Option<String>,
    /// A subtitle describing the action.
    pub description: Option<String>,
    /// Why the binary is asking.
    pub decision_reason: Option<String>,
    /// Permission updates the binary suggests, usable as `updated_permissions` in [`Decision::Allow`].
    pub suggestions: Vec<Value>,
}

/// What an MCP server asks the user, from `elicitation`: to fill in a form, or to open a page (to sign in,
/// say). The server's words are its own: show them as the server's, never as the app's.
#[derive(Debug, Clone, PartialEq)]
pub struct Elicitation {
    /// Identifies the request to [`Session::answer`].
    pub request_id: String,
    /// The MCP server that asks.
    pub server: String,
    /// What it says.
    pub message: String,
    /// The page to open, for a request of that kind; `None` for a form.
    pub url: Option<String>,
    /// The form's JSON Schema (`requested_schema`): an object whose `properties` are the fields. `null` for a
    /// page.
    pub schema: Value,
    /// The fields' names in the order the server listed them; empty when it did not say.
    pub order: Vec<String>,
}

/// The user's answer to an [`Event::Elicitation`].
#[derive(Debug, Clone, PartialEq)]
pub enum ElicitationAnswer {
    /// Yes: the form's values (an object, by field name), or `null` for a page the user opened.
    Accept(Value),
    /// No.
    Decline,
    /// Put away without an answer.
    Cancel,
}

/// The end of a turn, from a `result` message.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnResult {
    /// `success`, or an error kind such as `error_max_turns` or `error_during_execution`.
    pub subtype: String,
    /// Whether the binary marks the turn. That is not always a failure: besides an error kind and a
    /// request that failed, it marks a turn that finished (`success`, with the final reply text in
    /// `result`) when auto mode left calls of it unchecked, so that they did not run.
    pub is_error: bool,
    /// The final reply text, or the binary's own line on a request that failed.
    pub result: Option<String>,
    /// The session id.
    pub session_id: String,
    /// What the session has cost so far, as the binary estimates it.
    pub total_cost_usd: Option<f64>,
    /// Token counts of the turn: its own requests, not those of its subagents.
    pub usage: Usage,
    /// What every model has used for the session so far, subagents and the binary's own requests
    /// included (`modelUsage`): running totals, which a resumed session takes up where it left off.
    /// Empty when not said.
    pub model_usage: Vec<ModelUsage>,
    /// The context window of the model that answered (the largest, if several did); 0 when not said.
    pub context_window: u64,
    /// How many of the caller's messages still wait to be answered, each in a turn of its own that follows
    /// at once (`queued_turn_count`); 0 when not said.
    pub queued_turn_count: u64,
}

/// What one model has used for a session so far, as a `result` counts it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelUsage {
    /// The model's id.
    pub model: String,
    /// Uncached input tokens.
    pub input_tokens: u64,
    /// Output tokens.
    pub output_tokens: u64,
    /// Input tokens read from the prompt cache.
    pub cache_read_input_tokens: u64,
    /// Input tokens written to the prompt cache.
    pub cache_creation_input_tokens: u64,
    /// What that cost in USD, as the binary estimates it.
    pub cost_usd: f64,
}

/// One piece of a message's content.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    /// Text.
    Text(String),
    /// Thinking.
    Thinking(String),
    /// A tool call.
    ToolUse {
        /// The call's id.
        id: String,
        /// The tool's name.
        name: String,
        /// The tool's input.
        input: Value,
    },
    /// The outcome of a tool call.
    ToolResult {
        /// The call this answers.
        tool_use_id: String,
        /// The result as text; non-text parts appear as `[type]`.
        content: String,
        /// Whether the tool failed.
        is_error: bool,
    },
    /// Any other block, as received.
    Other(Value),
}

/// Token counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    /// Uncached input tokens.
    pub input_tokens: u64,
    /// Output tokens.
    pub output_tokens: u64,
    /// Input tokens read from the prompt cache.
    pub cache_read_input_tokens: u64,
    /// Input tokens written to the prompt cache.
    pub cache_creation_input_tokens: u64,
    /// How long what was written to the prompt cache is kept, in seconds: 3600 or 300, as the usage's
    /// `cache_creation` says; 0 when nothing was written, or it does not say.
    pub cache_ttl: u64,
}

/// Why a call into this crate failed.
#[derive(Debug)]
pub enum Error {
    /// No Claude Code binary was found.
    NotFound,
    /// The path names a `.cmd`/`.bat` script. Windows runs those through `cmd.exe`, which cannot be given
    /// arguments safely, so only a native `claude.exe` is run.
    BatchScript(PathBuf),
    /// An option was refused; the text says which and why.
    InvalidOption(String),
    /// The binary could not be started.
    Spawn(std::io::Error),
    /// Writing to the binary, or starting a reader thread, failed.
    Io(std::io::Error),
    /// The session is closed.
    Closed,
    /// [`Session::respond`] or [`Session::answer`] named a request that is not pending: unknown, already
    /// answered, or withdrawn.
    UnknownRequest(String),
    /// The binary did not report a version; the text says what happened.
    Version(String),
    /// The binary did not say what it offers; the text says what happened.
    NoInfo(String),
    /// The binary refused a request of this crate's, or answered it in a shape this crate does not know: a
    /// version that dropped or changed it. The text says which.
    Unsupported(String),
}

impl Error {
    /// This crate's error for one of what it shares with the other transports (`atroxabot-cli`).
    pub(crate) fn from_cli(error: atroxabot_cli::Error) -> Self {
        match error {
            atroxabot_cli::Error::BatchScript(path) => Self::BatchScript(path),
            atroxabot_cli::Error::Spawn(error) => Self::Spawn(error),
            atroxabot_cli::Error::Io(error) => Self::Io(error),
            atroxabot_cli::Error::Closed => Self::Closed,
            atroxabot_cli::Error::Timeout(_) => Self::Version("no answer within ten seconds".into()),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound if cfg!(windows) => f.write_str(
                "Claude Code not found: install the native claude.exe (irm https://claude.ai/install.ps1 | iex); \
                 npm's claude.cmd shim is not supported",
            ),
            Self::NotFound => f.write_str("Claude Code not found: install it or put `claude` on PATH"),
            Self::BatchScript(path) => {
                write!(f, "refusing to run batch script {}: use a native claude.exe", path.display())
            }
            Self::InvalidOption(why) => write!(f, "invalid option: {why}"),
            Self::Spawn(error) => write!(f, "failed to start the Claude Code binary: {error}"),
            Self::Io(error) => write!(f, "failed to talk to the Claude Code binary: {error}"),
            Self::Closed => f.write_str("the session is closed"),
            Self::UnknownRequest(id) => write!(f, "no pending request {id}"),
            Self::Version(why) => write!(f, "could not read the Claude Code version: {why}"),
            Self::NoInfo(why) => write!(f, "Claude Code did not report its models and account: {why}"),
            Self::Unsupported(why) => write!(f, "Claude Code does not answer the request as expected: {why}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Spawn(error) | Self::Io(error) => Some(error),
            _ => None,
        }
    }
}
