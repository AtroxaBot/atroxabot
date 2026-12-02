//! The Grok Build engine: an agent that thinks through the Grok Build CLI
//! (`grok`) the user installed and signed in to themselves.
//!
//! AtroxaBot starts that binary as published and talks to it in the Agent
//! Client Protocol of `grok agent stdio` (the `atroxabot-grok` crate), which
//! xAI documents for editors and for "your own bots and agent orchestration
//! apps". What an app may do with a Grok account is xAI's to say: the README's
//! "What xAI's terms allow" is the reference, with the pages it was read
//! from. Until those say more, a Grok session is treated as an Antigravity
//! one is: a person drives every session (nothing here sends Grok a message
//! by itself, and no account is switched by itself), and the sign-in never
//! leaves the binary. The user signs in with Grok's own `grok login`, in a
//! terminal; a session that is told it needs a sign-in asks the binary to use
//! the one it keeps (`cached_token`), never to open a browser, and nothing of
//! it is ever read, copied or sent anywhere. The app shows no plan limits for
//! it: Grok tells a client none, and reading them otherwise would take its
//! sign-in out of its files.
//!
//! How much Grok may do without asking is said on its command line as it
//! starts: an agent on full autonomy has it ask nothing, one on auto has its
//! own review decide, and every other level has it ask, and the agent's
//! autonomy answers what it settles (`acp.rs`). Nothing of an account's
//! folder is read or written: the app only names it (`GROK_HOME`).
//!
//! What an account offers is what `grok models` lists, which opens no
//! session; the levels of each model are said by the sessions that open, and
//! kept (`grok.json`).

use std::path::PathBuf;

use atroxabot_grok as sdk;

use crate::acp::{self, AcpAgent, Opening, Product};
use crate::agent::{Agent, Autonomy};
use crate::claude::TerminalCommand;
use crate::config::{Config, Connection, McpServer};
use crate::engine::AgentEvent;
use crate::session::Session;

/// What the engine says and keeps of Grok Build.
pub(crate) const PRODUCT: Product = Product {
    dialect: atroxabot_acp::Dialect::Grok,
    known: "grok.json",
    starting: "",
    sign_in: SIGN_IN,
    signing_in: "Grok Build is waiting for a sign-in",
};

/// What a session that needs a sign-in is told.
pub(crate) const SIGN_IN: &str = "Grok Build is not signed in. Sign in under Settings, Providers.";
/// Most that is told of a conversation Grok no longer has to the one started in its place, in bytes.
const CATCH_UP: usize = 24_000;

/// Where the user's Grok Build binary is, if it is installed.
#[must_use]
pub fn find_grok() -> Option<PathBuf> {
    sdk::find_cli()
}

/// xAI's own commands that install the Grok Build CLI (on Windows, then
/// elsewhere): they fetch the native binary and put it where [`find_grok`]
/// looks.
pub const GROK_INSTALL: (&str, &str) =
    ("irm https://x.ai/cli/install.ps1 | iex", "curl -fsSL https://x.ai/cli/install.sh | bash");

/// The command that installs Grok Build: xAI's own installer, which the app
/// only starts, in a terminal the user sees. Nothing of an account goes with
/// it: Grok Build is installed once for all of them.
#[must_use]
pub fn grok_install() -> TerminalCommand {
    TerminalCommand::shell_line(GROK_INSTALL.0, GROK_INSTALL.1)
}

/// The command that updates Grok Build: its own `grok update`, which the app
/// only starts, in a terminal the user sees. `None` when it is not installed.
#[must_use]
pub fn grok_update() -> Option<TerminalCommand> {
    let program = sdk::find_cli()?;
    let args = sdk::update_args().iter().map(|arg| arg.to_string_lossy().into_owned()).collect();
    Some(TerminalCommand { program, args, env: Vec::new() })
}

/// The command that signs the user in to the Grok account `connection`:
/// Grok's own `grok login`, which shows xAI's sign-in in the browser. The app
/// only starts it, in a terminal the user sees. `None` when Grok Build is not
/// installed.
#[must_use]
pub fn grok_login(connection: &Connection) -> Option<TerminalCommand> {
    let program = sdk::find_cli()?;
    let home = home(connection);
    // The folder must exist for Grok to keep the sign-in in it.
    if let Some(home) = &home {
        let _ = std::fs::create_dir_all(home);
    }
    let args = sdk::login_args().iter().map(|arg| arg.to_string_lossy().into_owned()).collect();
    let env = home.as_deref().map(sdk::home_env).unwrap_or_default();
    Some(TerminalCommand { program, args, env })
}

/// The folder that selects a Grok account: none for Grok's own `~/.grok`,
/// and otherwise where it keeps that account's sign-in, settings and
/// sessions (its `GROK_HOME`). What is in it is Grok's business.
fn home(connection: &Connection) -> Option<PathBuf> {
    Some(connection.config_dir.trim()).filter(|dir| !dir.is_empty()).map(PathBuf::from)
}

/// What the Grok account `connection` offers: whether it is signed in and
/// its models, as `grok models` says (which opens no session and uses
/// nothing), with the levels of each model as its sessions said them.
///
/// # Errors
/// The binary is not installed ([`sdk::Error::NotFound`]), could not be
/// started, or did not answer.
pub fn grok_info(connection: &Connection) -> Result<sdk::Info, sdk::Error> {
    let options = sdk::Options { home: home(connection), ..sdk::Options::default() };
    let listed = sdk::info(&options)?;
    let Ok(file) = Config::dir().map(|dir| dir.join(PRODUCT.known)) else { return Ok(listed) };
    if !listed.signed_in {
        acp::keep_info(&file, &connection.id, None);
        return Ok(listed);
    }
    let info = merged(acp::known_info(&file, &connection.id), listed);
    acp::keep_info(&file, &connection.id, Some(&info));
    Ok(info)
}

/// What `grok models` says now (`listed`), with what the account's sessions
/// said of its models and kept (`kept`): the levels of the models still
/// listed, and the model and level last in use where that model is still
/// listed.
fn merged(kept: Option<sdk::Info>, listed: sdk::Info) -> sdk::Info {
    let Some(kept) = kept else { return listed };
    let mut info = listed;
    let listed = |model: &str| info.catalog.models.iter().any(|listed| listed.id == model);
    let efforts: Vec<(String, Vec<sdk::Effort>)> =
        kept.efforts.into_iter().filter(|(model, _)| listed(model)).collect();
    let (model, effort) = if listed(&kept.catalog.model) {
        (kept.catalog.model, kept.catalog.effort)
    } else {
        (info.catalog.model.clone(), String::new())
    };
    info.catalog.efforts =
        efforts.iter().find(|(of, _)| *of == model).map(|(_, levels)| levels.clone()).unwrap_or_default();
    (info.catalog.model, info.catalog.effort, info.efforts) = (model, effort, efforts);
    info.commands = kept.commands;
    info
}

/// How much Grok may do without asking, for `autonomy`: said on its command
/// line, so that the user's own settings for Grok cannot make an agent that
/// asks into one that does not.
fn permission(autonomy: Autonomy) -> sdk::Permission {
    match autonomy {
        Autonomy::Full => sdk::Permission::Always,
        Autonomy::Auto => sdk::Permission::Auto,
        Autonomy::ReadOnly | Autonomy::Ask | Autonomy::Edits => sdk::Permission::Ask,
    }
}

/// How Grok is started for `agent` on `connection` in `session`, with `prompt` for the agent's own
/// instructions ([`Session::account_prompt`]).
fn options(
    agent: &Agent,
    connection: &Connection,
    session: &Session,
    mcp: &[McpServer],
    prompt: String,
) -> sdk::Options {
    let some = |text: &str| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
    let home = home(connection);
    if let Some(home) = &home {
        let _ = std::fs::create_dir_all(home);
    }
    let folder = session.folder();
    let resume = some(&session.remote).filter(|_| session.account == connection.id);
    sdk::Options {
        cli_path: None,
        env: Vec::new(),
        cwd: Some(folder).filter(|folder| !folder.as_os_str().is_empty()),
        home,
        model: some(&agent.model),
        effort: some(&agent.effort),
        permission: permission(agent.autonomy),
        // The agent's own instructions, as rules on top of Grok's own: who it is and how it works here.
        instructions: Some(prompt),
        // Another account keeps its own sessions: only the one that has this one can resume it.
        resume: resume.clone(),
        // Should Grok no longer have it, the one started in its place is told what was said.
        catch_up: resume.and_then(|_| some(&session.digest_before_last(CATCH_UP))),
        mcp_servers: acp::mcp_servers(mcp),
        // Asked to use the sign-in it keeps, never to open a browser for one.
        authenticate: true,
        client_version: env!("CARGO_PKG_VERSION").to_owned(),
    }
}

/// Starts Grok Build for `agent` on the account `connection`, in the folder of `session`, resuming the
/// session's conversation when this account has it. `mcp` are the app's own MCP servers, which Grok is given
/// for this run. `emit` is called on a reader thread with everything that happens.
///
/// # Errors
/// The binary is not installed or could not be started.
pub fn connect_grok(
    agent: &Agent,
    connection: &Connection,
    session: &Session,
    mcp: &[McpServer],
    emit: impl FnMut(AgentEvent) + Send + 'static,
) -> Result<AcpAgent, sdk::Error> {
    let (prompt, memory) = session.account_prompt(agent);
    let options = options(agent, connection, session, mcp, prompt);
    // On auto, Grok's own review is in force from the start: what it still asks is the user's.
    let opening =
        Opening { memory, resume: options.resume.is_some(), reviewed: options.permission == sdk::Permission::Auto };
    acp::start(PRODUCT, agent, connection, session, opening, |handler| sdk::connect(&options, handler), emit)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Asks the Grok Build installed here what the user's own account offers, and prints it. It opens no
    /// session and sends nothing, so nothing of the account's usage is spent.
    #[test]
    #[ignore = "live: needs the Grok Build CLI installed (and, to list models, signed in)"]
    fn live_grok_says_what_it_offers() {
        let info = sdk::info(&sdk::Options::default()).expect("Grok Build answers");
        eprintln!("version {}, signed in: {}", info.version, info.signed_in);
        for model in &info.catalog.models {
            eprintln!("  {} ({})", model.id, model.name);
        }
        eprintln!("default: {}", info.catalog.model);
        assert!(!info.version.is_empty());
    }

    #[test]
    fn the_installer_and_the_autonomy_are_as_xai_and_the_agent_say() {
        let installer = grok_install();
        assert!(installer.env.is_empty(), "installed once for every account");
        if cfg!(windows) {
            assert_eq!(installer.args[2], "irm https://x.ai/cli/install.ps1 | iex");
        } else {
            assert_eq!(installer.args[1], "curl -fsSL https://x.ai/cli/install.sh | bash");
        }
        assert_eq!(permission(Autonomy::Full), sdk::Permission::Always);
        assert_eq!(permission(Autonomy::Auto), sdk::Permission::Auto);
        for asks in [Autonomy::ReadOnly, Autonomy::Ask, Autonomy::Edits] {
            assert_eq!(permission(asks), sdk::Permission::Ask);
        }
    }

    #[test]
    fn what_a_session_said_is_kept_for_the_models_still_listed() {
        let level = |id: &str| sdk::Effort { id: id.into(), name: id.into() };
        let model = |id: &str| sdk::Model { id: id.into(), name: id.into(), description: String::new() };
        let kept = sdk::Info {
            version: "2.0.1".into(),
            signed_in: true,
            catalog: sdk::Catalog {
                models: vec![model("grok-4.6"), model("grok-4.7")],
                model: "grok-4.7".into(),
                efforts: vec![level("low"), level("high")],
                effort: "high".into(),
            },
            efforts: vec![
                ("grok-4.7".into(), vec![level("low"), level("high")]),
                ("grok-4.6".into(), vec![level("low")]),
            ],
            commands: Vec::new(),
        };
        let listed = sdk::Info {
            version: "2.0.3".into(),
            signed_in: true,
            catalog: sdk::Catalog {
                models: vec![model("grok-4.7"), model("composer-2.5")],
                model: "composer-2.5".into(),
                ..sdk::Catalog::default()
            },
            ..sdk::Info::default()
        };
        let info = merged(Some(kept.clone()), listed.clone());
        assert_eq!(info.version, "2.0.3");
        assert_eq!((info.catalog.model.as_str(), info.catalog.effort.as_str()), ("grok-4.7", "high"));
        assert_eq!(info.catalog.efforts.len(), 2);
        assert_eq!(info.efforts.len(), 1, "the model no longer listed goes");
        // A model no longer listed is no longer the one in use.
        let gone = sdk::Info { catalog: sdk::Catalog { model: "grok-4.6".into(), ..kept.catalog.clone() }, ..kept };
        let info = merged(Some(gone), listed.clone());
        assert_eq!((info.catalog.model.as_str(), info.catalog.effort.as_str()), ("composer-2.5", ""));
        assert_eq!(merged(None, listed.clone()), listed);
    }
}
