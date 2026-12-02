//! The transport that drives the user's installed Grok Build CLI (`grok`) through `grok agent stdio`.
//!
//! [`connect`] starts the Grok Build binary the user has installed, exactly as published, and talks to it in
//! the Agent Client Protocol (the `atroxabot-acp` crate, whose types this crate passes on), with the `x.ai/`
//! extensions Grok Build adds to it. This crate knows what is Grok Build's own: where the maker's installer puts
//! `grok`, its command line, the folder of each account (`GROK_HOME`), and what `grok models` says.
//!
//! The crate never sees a credential: the binary inherits the parent environment (plus [`Options::env`]) and
//! is signed in however the user set it up with `grok login`. When the binary says a sign-in is needed it is
//! asked to use the one it keeps, where the caller allows that ([`Options::authenticate`]), and never to open a
//! browser for one; otherwise the session ends with [`Event::SignInRequired`]. Signing in is `grok login`
//! ([`login_args`]), started by the caller in a terminal the user sees.
//!
//! Blocking I/O and std threads only.

use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub use atroxabot_acp::{
    ApprovalRequest, Catalog, Decision, Diff, Effort, Error, Event, Info, Input, McpServer, McpTransport, Model,
    PlanStatus, PlanStep, Question, QuestionRequest, Session, SlashCommand, TokenUsage, Tool, ToolKind, ToolStatus,
    TurnStatus, Value,
};
use atroxabot_acp::{find_binary, under};

/// How long `grok --version` and `grok models` may take.
const ASK_TIMEOUT: Duration = Duration::from_secs(30);
/// The variable that names the folder Grok Build keeps an account's sign-in, settings and sessions in.
const HOME: &str = "GROK_HOME";
/// The sign-in method Grok Build is asked to use: the one it keeps from `grok login`.
pub const CACHED_SIGN_IN: &str = "cached_token";
/// What `grok models` lists that is no model: it stands for whichever model a session is on.
const PLACEHOLDER: &str = "grok-build";

/// How much Grok Build may do without asking. It is chosen as the binary starts: a session started under one
/// stays under it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Permission {
    /// It asks before it changes anything or runs a command.
    #[default]
    Ask,
    /// Its own review lets through what it finds safe, and it asks about the rest.
    Auto,
    /// It asks nothing.
    Always,
}

/// How to launch the Grok Build binary. `Options::default()` is a plain session in the current directory, that
/// asks before it acts.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// The native `grok` binary to run; `None` discovers it with [`find_cli`].
    pub cli_path: Option<PathBuf>,
    /// Environment variables added to the inherited environment.
    pub env: Vec<(String, String)>,
    /// Working directory of the session; `None` uses the parent's.
    pub cwd: Option<PathBuf>,
    /// The folder of another account than the one `grok` uses by itself (its `GROK_HOME`): the binary keeps
    /// that account's sign-in, settings and sessions there. `None` is the user's own `~/.grok`.
    pub home: Option<PathBuf>,
    /// The model; `None` leaves the choice to Grok Build.
    pub model: Option<String>,
    /// How hard the model thinks, one of the levels the model lists; `None` leaves it as it is.
    pub effort: Option<String>,
    /// How much it may do without asking.
    pub permission: Permission,
    /// Instructions for the agent: rules on top of Grok Build's own system prompt.
    pub instructions: Option<String>,
    /// A session id to continue; `None` starts a new session. When the session cannot be continued a new one
    /// is started instead, after an [`Event::Warning`].
    pub resume: Option<String>,
    /// MCP servers the agent may use in this session.
    pub mcp_servers: Vec<McpServer>,
    /// A session id to continue could not be continued: what was said in it so far, which the agent is told
    /// before the first message of the session started in its place. `None` tells it nothing.
    pub catch_up: Option<String>,
    /// Whether to ask the binary to use the sign-in it keeps ([`CACHED_SIGN_IN`]) when it says a session needs
    /// one. It opens no browser for it. Without, a session that needs a sign-in ends with
    /// [`Event::SignInRequired`].
    pub authenticate: bool,
    /// The caller's version, reported to the binary as `clientInfo.version`; empty reports this crate's.
    pub client_version: String,
}

impl Options {
    /// The binary to run.
    fn program(&self) -> Result<PathBuf, Error> {
        match &self.cli_path {
            Some(path) => Ok(path.clone()),
            None => find_cli().ok_or(Error::NotFound),
        }
    }

    /// How the protocol's crate starts the binary for these options.
    fn launch(&self) -> Result<atroxabot_acp::Options, Error> {
        let mut env = self.home.as_deref().map(home_env).unwrap_or_default();
        env.extend(self.env.iter().cloned());
        Ok(atroxabot_acp::Options {
            dialect: atroxabot_acp::Dialect::Grok,
            program: self.program()?,
            args: build_args(self.permission),
            env,
            cwd: self.cwd.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
            // Grok Build offers no modes over the protocol: how much it may do is said as it starts.
            mode: None,
            instructions: self.instructions.clone(),
            resume: self.resume.clone(),
            mcp_servers: self.mcp_servers.clone(),
            catch_up: self.catch_up.clone(),
            authenticate: self.authenticate.then(|| CACHED_SIGN_IN.to_owned()),
            client_version: self.client_version.clone(),
            temp: None,
        })
    }
}

/// The binary's arguments: `agent stdio`, which talks the protocol over its standard streams, under the
/// permission chosen. It is said on the command line, so that what the user's own settings say cannot make an
/// agent that asks into one that does not.
fn build_args(permission: Permission) -> Vec<OsString> {
    let args: &[&str] = match permission {
        Permission::Ask => &["--permission-mode", "default", "agent", "stdio"],
        Permission::Auto => &["--permission-mode", "auto", "agent", "stdio"],
        Permission::Always => &["agent", "--always-approve", "stdio"],
    };
    args.iter().map(OsString::from).collect()
}

/// Starts the Grok Build binary for `options` and returns at once; the handshake and the opening of the
/// session happen on the reader thread, and end in an [`Event::Ready`]. See [`Session::connect`] for
/// `on_event`.
///
/// # Errors
/// [`Error::NotFound`] when no binary is found, and what [`Session::connect`] fails with.
pub fn connect(options: &Options, on_event: impl FnMut(Event) + Send + 'static) -> Result<Session, Error> {
    Session::connect(&options.launch()?, on_event)
}

/// What Grok Build offers for an account: its version, whether it is signed in and its models, from
/// `grok --version` and `grok models`, which open no session and use nothing of the account's usage. The
/// levels of each model are said by a session as it opens. Waits at most half a minute for each.
///
/// # Errors
/// The binary could not be started ([`Error::NotFound`], [`Error::BatchScript`], [`Error::Spawn`],
/// [`Error::Io`]), or did not answer in time ([`Error::Version`], [`Error::NoInfo`]). An account that is not
/// signed in is no error: [`Info::signed_in`] says so.
pub fn info(options: &Options) -> Result<Info, Error> {
    let program = options.program()?;
    let mut env = options.home.as_deref().map(home_env).unwrap_or_default();
    env.extend(options.env.iter().cloned());
    let version = atroxabot_acp::cli_version(&program, ASK_TIMEOUT)?;
    let listed = atroxabot_acp::run(&program, &["models"], &env, ASK_TIMEOUT).map_err(|error| match error {
        Error::Version(why) => Error::NoInfo(why),
        error => error,
    })?;
    let (signed_in, models, default) = parse_models(&listed);
    // It says nothing of a sign-in where it lists models: only a signed-in account lists them.
    let signed_in = signed_in.unwrap_or(!models.is_empty());
    if !signed_in {
        return Ok(Info { version, ..Info::default() });
    }
    Ok(Info {
        version,
        signed_in,
        catalog: Catalog { models, model: default, ..Catalog::default() },
        ..Info::default()
    })
}

/// What `grok models` printed: whether it says the account is signed in (`None` when it does not say), the
/// models it lists, and the one marked `(default)`. Its exit status says nothing: only its words do.
fn parse_models(output: &str) -> (Option<bool>, Vec<Model>, String) {
    let lower = output.to_lowercase();
    let signed_in = if lower.contains("you are logged in") {
        Some(true)
    } else if lower.contains("not authenticated") || lower.contains("not logged in") {
        Some(false)
    } else {
        None
    };
    let (mut models, mut default) = (Vec::<Model>::new(), String::new());
    for line in output.lines() {
        let Some(rest) = line.trim_start().strip_prefix(['-', '*']) else { continue };
        let mut words = rest.split_whitespace();
        let Some(id) = words.next().filter(|id| *id != PLACEHOLDER && id.len() <= 128) else { continue };
        if models.iter().any(|known| known.id == id) {
            continue;
        }
        let said: String = words.collect::<Vec<_>>().join(" ");
        if said.to_lowercase().contains("(default)") {
            id.clone_into(&mut default);
        }
        models.push(Model { id: id.to_owned(), name: display_name(id), description: String::new() });
    }
    (signed_in, models, default)
}

/// A model's id as a name: `grok-4.7` is `Grok 4.7`, `composer-2.5` is `Composer 2.5`.
fn display_name(id: &str) -> String {
    let word = |part: &str| {
        let mut letters = part.chars();
        letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
    };
    id.split(['-', '_']).filter(|part| !part.is_empty()).map(word).collect::<Vec<_>>().join(" ")
}

/// Finds the installed Grok Build binary: every `PATH` directory first, then where the maker's installer puts
/// it (`~/.grok/bin`, or under the user's own `GROK_HOME`). On Windows nothing but a native `grok.exe` is
/// returned, never the launcher script an npm install makes.
#[must_use]
pub fn find_cli() -> Option<PathBuf> {
    find_binary("grok", usual_dirs())
}

/// Where the installer puts `grok` besides `PATH`, which a desktop app often gets only the system's part of.
fn usual_dirs() -> Vec<PathBuf> {
    let own = env::var_os(HOME).filter(|home| !home.is_empty()).map(PathBuf::from);
    let home = |relative: &str| under(env::home_dir(), relative);
    let mut dirs = vec![under(own, "bin"), home(".grok/bin"), home(".local/bin")];
    if !cfg!(windows) {
        dirs.extend([Some(PathBuf::from("/usr/local/bin")), Some(PathBuf::from("/opt/homebrew/bin"))]);
    }
    dirs.into_iter().flatten().collect()
}

/// Runs `grok --version` and returns the version number, e.g. `2.0.3`. Waits at most half a minute.
///
/// # Errors
/// [`Error::BatchScript`] for a `.cmd`/`.bat` path on Windows, [`Error::Spawn`] when the binary cannot be started,
/// [`Error::Version`] when it does not answer in time or prints something else.
pub fn cli_version(path: &Path) -> Result<String, Error> {
    atroxabot_acp::cli_version(path, ASK_TIMEOUT)
}

/// The environment that selects another account's folder (`home`): where the binary keeps that account's
/// sign-in, settings and sessions, instead of the user's own `~/.grok`. What it keeps there stays its own:
/// nothing here reads or writes it.
#[must_use]
pub fn home_env(home: &Path) -> Vec<(String, String)> {
    vec![(HOME.to_owned(), home.to_string_lossy().into_owned())]
}

/// The binary's arguments for signing in: `grok login` shows the maker's sign-in in the browser, keeps the
/// sign-in and exits. It is the caller's to run in a terminal the user sees, with [`home_env`] for another
/// account's folder.
#[must_use]
pub fn login_args() -> Vec<OsString> {
    vec![OsString::from("login")]
}

/// The binary's arguments for updating itself: `grok update`, its own. It is the caller's to run in a terminal
/// the user sees.
#[must_use]
pub fn update_args() -> Vec<OsString> {
    vec![OsString::from("update")]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[OsString]) -> Vec<String> {
        args.iter().map(|arg| arg.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn how_much_it_may_do_is_said_on_its_command_line() {
        assert_eq!(strings(&build_args(Permission::Ask)), ["--permission-mode", "default", "agent", "stdio"]);
        assert_eq!(strings(&build_args(Permission::Auto)), ["--permission-mode", "auto", "agent", "stdio"]);
        assert_eq!(strings(&build_args(Permission::Always)), ["agent", "--always-approve", "stdio"]);
        assert_eq!(strings(&login_args()), ["login"]);
        assert_eq!(strings(&update_args()), ["update"]);
    }

    #[test]
    fn options_name_the_binary_and_the_account() {
        let options = Options {
            cli_path: Some(PathBuf::from("/bin/grok")),
            home: Some(PathBuf::from("/accounts/two")),
            env: vec![("A".into(), "B".into())],
            permission: Permission::Auto,
            authenticate: true,
            instructions: Some("Be brief.".into()),
            ..Options::default()
        };
        let launch = options.launch().unwrap();
        assert_eq!(launch.dialect, atroxabot_acp::Dialect::Grok);
        assert_eq!(launch.program, PathBuf::from("/bin/grok"));
        assert_eq!(launch.env, [("GROK_HOME".to_owned(), "/accounts/two".to_owned()), ("A".into(), "B".into())]);
        assert_eq!(strings(&launch.args)[1], "auto");
        assert_eq!(launch.authenticate.as_deref(), Some(CACHED_SIGN_IN));
        assert_eq!((launch.mode, launch.temp), (None, None));
        assert_eq!(Options::default().launch().map(|launch| launch.authenticate).ok().flatten(), None);
    }

    #[test]
    fn what_grok_models_says_is_read_from_its_words() {
        let listed = "You are logged in as someone.\n\nAvailable models:\n  - grok-4.7 (default)\n  * composer-2.5  fast\n  \
                      - grok-build\n  - grok-4.7\nnot a model line\n-\n";
        let (signed_in, models, default) = parse_models(listed);
        assert_eq!(signed_in, Some(true));
        let ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(ids, ["grok-4.7", "composer-2.5"]);
        assert_eq!((models[0].name.as_str(), models[1].name.as_str()), ("Grok 4.7", "Composer 2.5"));
        assert_eq!(default, "grok-4.7");
        assert_eq!(parse_models("Error: not authenticated. Run `grok login`.").0, Some(false));
        assert_eq!(parse_models("You are not logged in.").0, Some(false));
        assert_eq!(parse_models("").0, None);
    }

    #[test]
    fn a_missing_binary_is_a_spawn_error() {
        let missing = env::temp_dir().join("atroxabot-no-such-dir").join("grok.exe");
        let options = Options { cli_path: Some(missing.clone()), ..Options::default() };
        assert!(matches!(connect(&options, |_| {}), Err(Error::Spawn(_))));
        assert!(matches!(info(&options), Err(Error::Spawn(_))));
        assert!(matches!(cli_version(&missing), Err(Error::Spawn(_))));
    }
}
