//! AtroxaBot's agents, sessions and engines.
//!
//! * [`Agent`]: who the user talks to; [`Records`] keeps them in `~/.atroxabot/agents/`.
//! * [`Session`]: a conversation with an agent; [`SessionStore`] keeps them in `~/.atroxabot/sessions/`.
//! * [`Config`]: settings and the [`Connection`]s agents think through.
//! * Engines: [`ClaudeAgent`] drives the user's own Claude Code installation
//!   (see the `atroxabot-claude-agent` crate), [`CodexAgent`] the user's own
//!   Codex (the `atroxabot-codex` crate), [`AcpAgent`] the user's own
//!   Antigravity or Grok Build (the `atroxabot-antigravity` and `atroxabot-grok`
//!   crates, over the `atroxabot-acp` crate); [`ApiEngine`] runs the agent
//!   loop over Anthropic's Messages API or any OpenAI-compatible gateway
//!   with the tools in [`tools`]. All report a turn as [`AgentEvent`]s.
//!
//! * [`skills`]: the skills every agent has, and the repositories they come from.
//! * [`notes`]: what an agent keeps between its sessions, its own and each project's.
//! * [`lead`]: the session of an agent that has its other sessions at hand.
//! * [`worktree`]: a git worktree of its own for a session, and the cleaning up after it.
//! * [`update`]: the newest release, looked for and installed when the user asks.
//!
//! All network calls and tools are blocking; run them off the UI thread.

mod acp;
mod agent;
mod antigravity;
pub mod attach;
mod claude;
mod client;
mod codex;
mod completions;
mod config;
mod deepseek;
mod elicit;
mod engine;
mod error;
pub mod git;
mod grok;
mod known;
pub mod lead;
mod mcp;
mod messages;
pub mod notes;
mod openai;
mod pattern;
pub mod picture;
pub mod process;
pub mod pull;
mod responses;
mod session;
pub mod skills;
pub mod speech;
mod sse;
pub mod stats;
pub mod tools;
pub mod update;
pub mod worktree;

pub use acp::{AcpAgent, acp_info, acp_login};
pub use agent::{Agent, AgentVoice, Autonomy, CALL_ENDED, CALL_STARTED, FOLLOW_UP, INTERRUPTING, Records};
pub use antigravity::{
    ANTIGRAVITY_INSTALL, antigravity_install, antigravity_update, connect_antigravity, find_antigravity,
};
pub use atroxabot_acp::{
    Catalog as AcpCatalog, Effort as AcpEffort, Error as AcpError, Info as AcpInfo, Model as AcpModel,
};
pub use atroxabot_claude_agent::{
    Error as ClaudeError, Info as ClaudeInfo, McpServerStatus as ClaudeMcpServer, ModelInfo as ClaudeModel,
    SlashCommand as ClaudeCommand,
};
pub use atroxabot_codex::{
    Account as CodexAccount, Error as CodexError, Info as CodexInfo, Model as CodexModel, RateLimits as CodexLimits,
};
pub use claude::{
    CLAUDE_INSTALL, ClaudeAgent, PlanCheck, SYNTHETIC, TerminalCommand, claude_connectors, claude_info, claude_install,
    claude_login, claude_update, claude_usage, find_claude,
};
pub use client::{Amount, Balance, Client, Model};
pub use codex::{
    CODEX_INSTALL, CodexAgent, codex_info, codex_install, codex_limits, codex_login, codex_mcp_config, codex_update,
    find_codex,
};
pub use config::{Config, Connection, ConnectionKind, McpServer, Notifications, VoiceSettings, lock_instance};
pub use engine::{AgentEvent, ApiEngine, Ask, Control, DISMISSED, FollowUp, Inbox, LimitWindow, Limits, Verdict};
pub use error::{Error, Result, Told};
pub use grok::{GROK_INSTALL, connect_grok, find_grok, grok_install, grok_update};
pub use known::{KnownModel, KnownModels, load_models, save_models};
pub use mcp::{McpHub, claude_mcp_config};
pub use responses::{
    Completion, InputItem, Picture, ResponseRequest, Role, StreamEvent, ToolCall, ToolSpec, Usage, Wire,
};
pub use session::{
    Block, Choice, ContextPart, Entry, Fork, Kept, Lead, Led, Reply, SearchHit, Sender, Session, SessionStore,
    SessionSummary, Spending, Spent, Todo, TodoState, ToolUse, new_id, unix_now,
};
pub use worktree::Worktree;
