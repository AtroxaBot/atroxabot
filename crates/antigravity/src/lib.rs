//! The transport that drives the user's installed Antigravity CLI (`agy`) through `agy acp`.
//!
//! [`connect`] starts the Antigravity binary the user has installed, exactly as published, and talks to it in
//! the Agent Client Protocol (the `atroxabot-acp` crate, whose types this crate passes on). This crate knows
//! what is Antigravity's own: where Google's installer puts `agy`, its command line, and the folder of each
//! account.
//!
//! The crate never sees a credential: the binary inherits the parent environment (plus [`Options::env`]) and
//! is signed in however the user set it up with `agy`. When the binary says a sign-in is needed it is asked
//! to use the one it has, where the caller allows that ([`Options::authenticate`]), and otherwise the session
//! ends with [`Event::SignInRequired`]; signing in is `agy acp --login` ([`login_args`]) and updating
//! `agy update` ([`update_args`]), each started by the caller in a terminal the user sees.
//!
//! Blocking I/O and std threads only.

mod cli;

use std::path::PathBuf;
use std::time::Duration;

pub use atroxabot_acp::{
    ApprovalRequest, Catalog, Decision, Diff, Effort, Error, Event, Info, Input, McpServer, McpTransport, Model,
    PlanStatus, PlanStep, Question, QuestionRequest, Session, SlashCommand, TokenUsage, Tool, ToolKind, ToolStatus,
    TurnStatus, Value,
};
pub use cli::{find_cli, login_args, profile_env, update_args};

/// How to launch the Antigravity binary. `Options::default()` is a plain session in the current directory.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// The native `agy` binary to run; `None` discovers it with [`find_cli`].
    pub cli_path: Option<PathBuf>,
    /// Environment variables added to the inherited environment.
    pub env: Vec<(String, String)>,
    /// Working directory of the session; `None` uses the parent's.
    pub cwd: Option<PathBuf>,
    /// The folder of another account than the one `agy` uses by itself: the binary keeps that account's
    /// sign-in, settings and conversations there. `None` is the user's own `~/.gemini`.
    pub profile: Option<PathBuf>,
    /// The model; `None` leaves the choice to Antigravity.
    pub model: Option<String>,
    /// How hard the model thinks, one of the levels the model lists; `None` leaves it as it is.
    pub effort: Option<String>,
    /// The mode the session works in, as the binary names them: `default` asks before it acts, `auto` has
    /// Antigravity's own review decide what is safe and asks about the rest. One the session does not offer
    /// is not asked for: the session then works in `default`. `None` leaves the mode as it is.
    pub mode: Option<String>,
    /// Instructions for the agent, added to Antigravity's own system prompt where the binary takes them.
    pub instructions: Option<String>,
    /// A session id to continue; `None` starts a new session. When the session cannot be continued a new one
    /// is started instead, after an [`Event::Warning`].
    pub resume: Option<String>,
    /// MCP servers the agent may use in this session.
    pub mcp_servers: Vec<McpServer>,
    /// A session id to continue could not be continued: what was said in it so far, which the agent is told
    /// before the first message of the session started in its place. `None` tells it nothing.
    pub catch_up: Option<String>,
    /// The sign-in method to ask the binary to use (`oauth-personal` is a Google account) when it says a
    /// session needs one, as Google's page on `agy acp` has a client do. That lets it use the sign-in it
    /// already has; where it has none it shows Google's sign-in in the user's browser and waits for it
    /// ([`Event::SigningIn`]), or says it cannot. It never shows this crate a credential. `None` never asks:
    /// a session that needs a sign-in ends with [`Event::SignInRequired`].
    pub authenticate: Option<String>,
    /// The caller's version, reported to the binary as `clientInfo.version`; empty reports this crate's.
    pub client_version: String,
    /// A folder of the caller's for what the binary unpacks each time it starts, about a gigabyte. Every
    /// process gets a folder of its own in it as its temporary folder, which is removed once the process has
    /// ended, also when it had to be killed and could not clean up after itself; what an earlier run of the
    /// caller left there is removed too. `None` leaves the binary the system's temporary folder, and what
    /// a killed process left in it.
    pub temp: Option<PathBuf>,
}

impl Options {
    /// How the protocol's crate starts the binary for these options.
    fn launch(&self) -> Result<atroxabot_acp::Options, Error> {
        let program = match &self.cli_path {
            Some(path) => path.clone(),
            None => find_cli().ok_or(Error::NotFound)?,
        };
        let mut env = self.profile.as_deref().map(profile_env).unwrap_or_default();
        env.extend(self.env.iter().cloned());
        Ok(atroxabot_acp::Options {
            dialect: atroxabot_acp::Dialect::Antigravity,
            program,
            args: cli::build_args(self),
            env,
            cwd: self.cwd.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
            mode: self.mode.clone(),
            instructions: self.instructions.clone(),
            resume: self.resume.clone(),
            mcp_servers: self.mcp_servers.clone(),
            catch_up: self.catch_up.clone(),
            authenticate: self.authenticate.clone(),
            client_version: self.client_version.clone(),
            temp: self.temp.clone(),
        })
    }
}

/// Starts the Antigravity binary for `options` and returns at once; the handshake and the opening of the
/// session happen on the reader thread, and end in an [`Event::Ready`]. The binary unpacks itself each time it
/// starts, which can take a minute. See [`Session::connect`] for `on_event`.
///
/// # Errors
/// [`Error::NotFound`] when no binary is found, and what [`Session::connect`] fails with.
pub fn connect(options: &Options, on_event: impl FnMut(Event) + Send + 'static) -> Result<Session, Error> {
    Session::connect(&options.launch()?, on_event)
}

/// What Antigravity offers for an account: its models, how hard each can think and the commands it takes.
/// Starts the binary, opens a session in [`Options::cwd`] without sending it a message, so nothing of the
/// account's quota is used, and ends it; what the binary kept of that empty session is removed again. The
/// binary makes `.gemini` and `.agents` folders in the working directory: give it a folder of no account.
/// Waits at most `timeout` in all; the binary alone can take a minute to start.
///
/// # Errors
/// The binary could not be started ([`Error::NotFound`], [`Error::BatchScript`], [`Error::InvalidOption`],
/// [`Error::Spawn`], [`Error::Io`]), or ended first, refused or did not answer in time ([`Error::NoInfo`]). An
/// account that is not signed in is no error: [`Info::signed_in`] says so.
pub fn info(options: &Options, timeout: Duration) -> Result<Info, Error> {
    let (info, opened) = atroxabot_acp::info(&options.launch()?, timeout)?;
    if let Some(session) = opened {
        cli::forget_conversation(options.profile.as_deref(), &session);
    }
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_name_the_binary_and_the_account() {
        let options = Options {
            cli_path: Some(PathBuf::from("/bin/agy")),
            profile: Some(PathBuf::from("/accounts/two")),
            env: vec![("A".into(), "B".into())],
            model: Some("flash".into()),
            ..Options::default()
        };
        let launch = options.launch().unwrap();
        assert_eq!(launch.dialect, atroxabot_acp::Dialect::Antigravity);
        assert_eq!(launch.program, PathBuf::from("/bin/agy"));
        assert_eq!(launch.args[0], "acp");
        assert!(launch.env.iter().any(|(key, value)| key == "GEMINI_HOME" && value == "/accounts/two"));
        assert_eq!(launch.env.last(), Some(&("A".to_owned(), "B".to_owned())), "the caller's own come last");
        assert_eq!(launch.model.as_deref(), Some("flash"));
        let missing = std::env::temp_dir().join("atroxabot-no-such-dir").join("agy.exe");
        let options = Options { cli_path: Some(missing), ..Options::default() };
        assert!(matches!(connect(&options, |_| {}), Err(Error::Spawn(_))));
        assert!(matches!(info(&options, Duration::from_secs(1)), Err(Error::Spawn(_))));
    }
}
