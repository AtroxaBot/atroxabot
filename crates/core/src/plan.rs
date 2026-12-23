//! Asking the tool behind an account where the account's plan limits stand:
//! Claude Code and Antigravity each have a `/usage` of their own, which asks
//! their maker with their own sign-in and uses nothing of the plan. A Codex
//! account says it along with who is signed in ([`codex_info`](crate::codex_info)),
//! and Grok Build says nothing of it to a client.

use crate::config::{Connection, ConnectionKind};
use crate::engine::Limits;

/// What asking where an account's plan limits stand came to.
#[derive(Debug, Clone, PartialEq)]
pub enum PlanCheck {
    /// Where they stand now.
    Limits {
        /// The windows, named as the replies name them; no status is said.
        limits: Limits,
        /// Whether every window is in them. Otherwise Claude Code answered
        /// from what it kept, which says nothing of the models' own weeks.
        complete: bool,
    },
    /// Plan limits do not apply to how the account signs in: an API key or a
    /// cloud provider.
    NoPlan,
    /// They could not be had just now: Anthropic's usage page did not
    /// answer, or asked Claude Code to wait.
    Unavailable,
}

/// Why where an account's plan limits stand could not be asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    /// The tool refused the question, or answered it in a shape not known here: the app needs an update.
    Unknown(String),
    /// The installed tool is older than the question: it needs an update.
    Outdated(String),
    /// The tool is not installed, could not be started, or did not answer in time.
    Failed(String),
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::Unknown(why) | Self::Outdated(why) | Self::Failed(why)) = self;
        f.write_str(why)
    }
}

impl std::error::Error for PlanError {}

/// Where the plan limits of the Claude or Antigravity account `connection`
/// stand, as its tool's own `/usage` says. `local` turns a time of this
/// computer's clock, written as Unix seconds as if it were UTC, into the
/// real ones (Antigravity writes its times so). It starts the tool and takes
/// some seconds: call it off the UI thread, and only for a user who looks.
///
/// # Errors
/// See [`PlanError`].
pub fn plan_usage(connection: &Connection, local: impl Fn(u64) -> Option<u64>) -> Result<PlanCheck, PlanError> {
    match connection.kind {
        ConnectionKind::ClaudeAgent => crate::claude::claude_usage(connection).map_err(|error| match error {
            atroxabot_claude_agent::Error::Unsupported(why) => PlanError::Unknown(why),
            error => PlanError::Failed(error.to_string()),
        }),
        ConnectionKind::Antigravity => crate::antigravity::antigravity_usage(connection, local),
        _ => Err(PlanError::Failed("this provider is not asked about a plan's limits".into())),
    }
}
