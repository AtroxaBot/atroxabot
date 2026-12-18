//! The Antigravity engine: an agent that thinks through the Antigravity CLI
//! (`agy`) the user installed and signed in to themselves.
//!
//! AtroxaBot starts that binary as published and talks to it in the Agent
//! Client Protocol of `agy acp` (the `atroxabot-antigravity` crate). What it
//! may do with it is Google's to say, not Anthropic's or OpenAI's: the
//! "What Google's terms allow" in `docs/ACCOUNTS.md` is the reference, with the pages it
//! was read from. In short: a person drives every session (nothing here
//! sends Antigravity a message by itself, and no account is switched by
//! itself), and the sign-in never leaves the binary. The user signs in with
//! Antigravity's own `agy acp --login`, in a terminal; a session that is
//! told it needs a sign-in asks the binary to use the one it has
//! (`authenticate`), as Google's page on `agy acp` has a client do, and
//! nothing of it is ever read, copied or sent anywhere. One process serves
//! one session for as long as it is open; the conversation itself is
//! Antigravity's, resumed by its id.
//!
//! In an account's folder the app puts two things and removes one: the
//! user's own instructions for every Antigravity ([`share_rules`]), and the
//! empty conversation its own question about the account left.
//!
//! The session runs on the engine every agent of the protocol shares
//! (`acp.rs`), whose policy answers what the agent's autonomy settles. An agent
//! on auto works in Antigravity's own `auto` mode where the session offers
//! it: Antigravity's review then lets through what it finds safe, and what
//! it still asks is the user's. Every other level keeps the session in
//! `default`, where it asks first.
//!
//! The binary unpacks itself each time it starts, which takes a while. So
//! what an account offers is asked once and kept (`antigravity.json`), and
//! read anew only when the user asks for that.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use atroxabot_antigravity as sdk;
use serde_json::{Map, Value};

use crate::acp::{self, AUTO_MODE, AcpAgent, Opening, Product};
use crate::agent::{Agent, Autonomy};
use crate::claude::TerminalCommand;
use crate::config::{Config, Connection, McpServer, write_private};
use crate::engine::AgentEvent;
use crate::session::Session;

/// What the engine says and keeps of Antigravity.
pub(crate) const PRODUCT: Product = Product {
    dialect: atroxabot_acp::Dialect::Antigravity,
    known: "antigravity.json",
    starting: "Starting Antigravity: it takes up to a minute",
    sign_in: SIGN_IN,
    signing_in: "Antigravity opened Google's sign-in in your browser: it goes on once you are signed in",
};

/// How long Antigravity gets to say what it offers: it unpacks itself first, and each model is asked in turn.
const INFO_TIMEOUT: Duration = Duration::from_secs(150);
/// Its name for the mode in which it asks before it acts.
const ASKING_MODE: &str = "default";
/// What a session that needs a sign-in is told.
pub(crate) const SIGN_IN: &str = "Antigravity is not signed in. Sign in under Settings, Providers.";
/// Antigravity's name for signing in with a Google account, which it is asked to use where a session needs one.
const SIGN_IN_METHOD: &str = "oauth-personal";
/// Most that is told of a conversation Antigravity no longer has to the one started in its place, in bytes.
const CATCH_UP: usize = 24_000;
/// The user's own instructions for every Antigravity, which it reads from the folder of the account.
const RULES: [&str; 2] = ["AGENTS.md", "GEMINI.md"];
/// Where an account's folder says which of them the app put there, so that one the user wrote stays theirs.
const RULES_RECORD: &str = ".atroxabot-rules.json";

/// Where the user's Antigravity binary is, if it is installed.
#[must_use]
pub fn find_antigravity() -> Option<PathBuf> {
    sdk::find_cli()
}

/// Google's own commands that install the Antigravity CLI (on Windows, then
/// elsewhere): they fetch the native binary from Google, check it and put it
/// where [`find_antigravity`] looks.
pub const ANTIGRAVITY_INSTALL: (&str, &str) = (
    "irm https://antigravity.google/cli/install.ps1 | iex",
    "curl -fsSL https://antigravity.google/cli/install.sh | bash",
);

/// The command that installs Antigravity: Google's own installer, which the
/// app only starts, in a terminal the user sees. Nothing of an account goes
/// with it: Antigravity is installed once for all of them.
#[must_use]
pub fn antigravity_install() -> TerminalCommand {
    TerminalCommand::shell_line(ANTIGRAVITY_INSTALL.0, ANTIGRAVITY_INSTALL.1)
}

/// The command that updates Antigravity: its own `agy update`, which the app
/// only starts, in a terminal the user sees. It also updates itself as it
/// runs; this is for not waiting for that. `None` when it is not installed.
#[must_use]
pub fn antigravity_update() -> Option<TerminalCommand> {
    let program = sdk::find_cli()?;
    let args = sdk::update_args().iter().map(|arg| arg.to_string_lossy().into_owned()).collect();
    Some(TerminalCommand { program, args, env: Vec::new() })
}

/// The command that signs the user in to the Antigravity account
/// `connection`: Antigravity's own `agy acp --login`, which shows Google's
/// sign-in. The app only starts it, in a terminal the user sees. `None` when
/// Antigravity is not installed.
#[must_use]
pub fn antigravity_login(connection: &Connection) -> Option<TerminalCommand> {
    let program = sdk::find_cli()?;
    let profile = profile(connection);
    // The folder must exist for Antigravity to keep the sign-in in it.
    if let Some(profile) = &profile {
        let _ = std::fs::create_dir_all(profile);
    }
    let args = sdk::login_args(profile.as_deref()).iter().map(|arg| arg.to_string_lossy().into_owned()).collect();
    let env = profile.as_deref().map(sdk::profile_env).unwrap_or_default();
    Some(TerminalCommand { program, args, env })
}

/// Where each Antigravity process unpacks itself: a folder of the app's, so that what a process the app
/// had to end left there (about a gigabyte) is taken away again.
fn temp_root() -> Option<PathBuf> {
    Config::dir().ok().map(|dir| dir.join("cache").join("antigravity"))
}

/// The folder that selects an Antigravity account: none for Antigravity's
/// own default, and otherwise where it keeps that account's sign-in, settings
/// and conversations. What is in it is Antigravity's business.
fn profile(connection: &Connection) -> Option<PathBuf> {
    Some(connection.config_dir.trim()).filter(|dir| !dir.is_empty()).map(PathBuf::from)
}

/// The user's own Antigravity folder: `~/.gemini`, or where `GEMINI_HOME` says.
fn own_gemini() -> Option<PathBuf> {
    let named = std::env::var_os("GEMINI_HOME").filter(|home| !home.is_empty()).map(PathBuf::from);
    named.or_else(|| std::env::home_dir().map(|home| home.join(".gemini")))
}

/// Brings the user's own instructions for every Antigravity ([`RULES`] in `own`, their `~/.gemini`) into the
/// folder of an account of the app's (`profile`), where Antigravity looks for that account's: without them
/// such an account would not follow what the first one does. They are copies, made anew at each start, and
/// what was copied is recorded there ([`RULES_RECORD`]): a file the user wrote or changed in the account's
/// folder is theirs and stays as it is, and a copy whose original is gone goes too. Nothing else in the
/// folder is read, and nothing of a sign-in is among these.
fn share_rules(own: &Path, profile: &Path) {
    if own == profile {
        return;
    }
    let record = profile.join(RULES_RECORD);
    let read = |file: &Path| std::fs::read_to_string(file).ok();
    let kept: Option<Map<String, Value>> = read(&record).and_then(|kept| serde_json::from_str(&kept).ok());
    let before = kept.unwrap_or_default();
    let mut copied = before.clone();
    for name in RULES {
        let (theirs, ours) = (own.join(name), profile.join(name));
        let current = read(&ours);
        let put_here = copied.get(name).and_then(Value::as_str);
        // One the app did not put there, or that was changed since, is the user's.
        if ours.exists() && (current.is_none() || current.as_deref() != put_here) {
            copied.remove(name);
            continue;
        }
        match read(&theirs) {
            Some(source) if current.as_deref() == Some(source.as_str()) || std::fs::write(&ours, &source).is_ok() => {
                copied.insert(name.to_owned(), Value::String(source));
            }
            // Its original is gone (or could not be copied): so is what was copied of it.
            _ => {
                if current.is_some() {
                    let _ = std::fs::remove_file(&ours);
                }
                copied.remove(name);
            }
        }
    }
    if copied != before {
        let _ = write_private(&record, Value::Object(copied).to_string().as_bytes());
    }
}

/// What Antigravity offers for the account `connection`: its models, how
/// hard each can think, its version and whether it is signed in. What was
/// learned before is said again without starting anything; `fresh` reads it
/// anew, which starts the binary (without sending it a message, so nothing is
/// used) and takes it a while. One account at a time. Call it off the UI
/// thread.
///
/// # Errors
/// The binary is not installed ([`sdk::Error::NotFound`]), could not be
/// started, or did not answer.
pub fn antigravity_info(connection: &Connection, fresh: bool) -> Result<sdk::Info, sdk::Error> {
    /// Held while the binary is asked: several accounts start one Antigravity after another.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    if sdk::find_cli().is_none() {
        return Err(sdk::Error::NotFound);
    }
    let known = Config::dir().ok().map(|dir| dir.join(PRODUCT.known));
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    if !fresh && let Some(info) = known.as_deref().and_then(|file| acp::known_info(file, &connection.id)) {
        return Ok(info);
    }
    // It leaves folders of its own where it is started: not in a project of the user's.
    let scratch = std::env::temp_dir().join("atroxabot-antigravity");
    let _ = std::fs::create_dir_all(&scratch);
    let profile = profile(connection);
    let options = sdk::Options {
        cwd: Some(scratch),
        // An account of the app's is asked to use the sign-in it has: started as it is, Antigravity shows no
        // sign-in of its own for that. The user's own is not asked here: with no sign-in to use it would open
        // Google's page in the browser, which only something the user sent may bring about (a session does).
        authenticate: profile.as_ref().map(|_| SIGN_IN_METHOD.to_owned()),
        profile,
        client_version: env!("CARGO_PKG_VERSION").to_owned(),
        temp: temp_root(),
        ..sdk::Options::default()
    };
    let info = sdk::info(&options, INFO_TIMEOUT)?;
    if let Some(file) = &known {
        // An account that is signed out is asked again the next time.
        acp::keep_info(file, &connection.id, Some(&info).filter(|info| info.signed_in));
    }
    Ok(info)
}

/// How Antigravity is started for `agent` on `connection` in `session`, with `prompt` for the agent's own
/// instructions ([`Session::account_prompt`]).
fn options(
    agent: &Agent,
    connection: &Connection,
    session: &Session,
    mcp: &[McpServer],
    prompt: String,
) -> sdk::Options {
    let some = |text: &str| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
    let profile = profile(connection);
    if let Some(profile) = &profile {
        let _ = std::fs::create_dir_all(profile);
        // An account of its own follows the user's own instructions for every Antigravity too.
        if let Some(own) = own_gemini() {
            share_rules(&own, profile);
        }
    }
    let folder = session.folder();
    let resume = some(&session.remote).filter(|_| session.account == connection.id);
    sdk::Options {
        cli_path: None,
        env: Vec::new(),
        cwd: Some(folder).filter(|folder| !folder.as_os_str().is_empty()),
        profile,
        model: some(&agent.model),
        effort: some(&agent.effort),
        // Antigravity's own review for an agent on auto; every other level has it ask, and the level answers.
        mode: Some(if agent.autonomy == Autonomy::Auto { AUTO_MODE } else { ASKING_MODE }.to_owned()),
        // The agent's own instructions, on top of Antigravity's: who it is and how it works here.
        instructions: Some(prompt),
        // Another account keeps its own conversations: only the one that has this one can resume it.
        resume: resume.clone(),
        // Should Antigravity no longer have it, the one started in its place is told what was said.
        catch_up: resume.and_then(|_| some(&session.digest_before_last(CATCH_UP))),
        mcp_servers: acp::mcp_servers(mcp),
        // Asked to use the sign-in it has, as Google's page on `agy acp` has a client do; the sign-in stays its own.
        authenticate: Some(SIGN_IN_METHOD.to_owned()),
        client_version: env!("CARGO_PKG_VERSION").to_owned(),
        temp: temp_root(),
    }
}

/// Starts Antigravity for `agent` on the account `connection`, in the folder of `session`, resuming the
/// session's conversation when this account has it. `mcp` are the app's own MCP servers, which Antigravity is
/// given for this run. `emit` is called on a reader thread with everything that happens.
///
/// # Errors
/// The binary is not installed or could not be started.
pub fn connect_antigravity(
    agent: &Agent,
    connection: &Connection,
    session: &Session,
    mcp: &[McpServer],
    emit: impl FnMut(AgentEvent) + Send + 'static,
) -> Result<AcpAgent, sdk::Error> {
    let (prompt, memory) = session.account_prompt(agent);
    let options = options(agent, connection, session, mcp, prompt);
    // Its review is in force once it says it works in `auto`.
    let opening = Opening { memory, resume: options.resume.is_some(), reviewed: false };
    acp::start(PRODUCT, agent, connection, session, opening, |handler| sdk::connect(&options, handler), emit)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Asks the Antigravity installed here what the user's own account offers, and prints it. It sends
    /// no message, so nothing of the account's quota is used; it starts the binary, which takes a while.
    #[test]
    #[ignore = "live: needs the Antigravity CLI installed (and, to list models, signed in)"]
    fn live_antigravity_says_what_it_offers() {
        let scratch = std::env::temp_dir().join("atroxabot-antigravity");
        std::fs::create_dir_all(&scratch).unwrap();
        let options = sdk::Options { cwd: Some(scratch), ..sdk::Options::default() };
        let started = std::time::Instant::now();
        let info = sdk::info(&options, INFO_TIMEOUT).expect("Antigravity answers");
        eprintln!("answered in {:.1?}: version {}, signed in: {}", started.elapsed(), info.version, info.signed_in);
        eprintln!("model in use: {} at {}", info.catalog.model, info.catalog.effort);
        for model in &info.catalog.models {
            let levels = info.efforts.iter().find(|(of, _)| *of == model.id).map(|(_, levels)| levels.as_slice());
            let levels: Vec<&str> = levels.unwrap_or_default().iter().map(|level| level.id.as_str()).collect();
            eprintln!("  {} ({}): {levels:?}", model.id, model.name);
        }
        let commands: Vec<&str> = info.commands.iter().map(|command| command.name.as_str()).collect();
        eprintln!("commands: {commands:?}");
        // Asking Antigravity's own `/usage` when the user looks is what Google allows for plan limits.
        let usage = commands.iter().any(|command| command.trim_start_matches('/') == "usage");
        eprintln!("`/usage` over ACP: {}", if usage { "offered" } else { "NOT OFFERED" });
        assert!(!info.version.is_empty(), "the handshake names a version");
        assert!(!info.signed_in || !info.catalog.models.is_empty(), "a signed-in account has models");
        if info.signed_in {
            eprintln!("VERDICT: a session opens without `authenticate`: the settings' check is right as it is.");
            return;
        }
        // The open question: a session asks Antigravity to use its sign-in (`authenticate`) when told it
        // needs one, and the settings' check of the user's own account does not, lest a browser opens.
        // Signed in with `agy acp --login` and still "not signed in" here means that check has to.
        eprintln!("NOT SIGNED IN without `authenticate`. If `agy` IS signed in on this machine, set");
        eprintln!("ATROXABOT_AGY_AUTHENTICATE=1 and run this again: it then asks agy to use its sign-in.");
        eprintln!("(Signed out, that makes agy open Google's sign-in in the browser and wait.)");
        if std::env::var_os("ATROXABOT_AGY_AUTHENTICATE").is_none() {
            return;
        }
        let asked = sdk::Options { authenticate: Some("oauth-personal".into()), ..options };
        let info = sdk::info(&asked, INFO_TIMEOUT).expect("Antigravity answers");
        eprintln!("with `authenticate`: signed in: {}, {} models", info.signed_in, info.catalog.models.len());
        if info.signed_in {
            eprintln!("VERDICT: agy needs `authenticate` to use the sign-in it has: the check must send it too.");
        }
    }

    #[test]
    fn an_account_of_the_apps_gets_the_users_own_instructions() {
        let root = std::env::temp_dir().join(format!("atroxabot-agy-rules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (own, profile) = (root.join("own"), root.join("account"));
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(&profile).unwrap();
        let read = |file: PathBuf| std::fs::read_to_string(file).ok();
        std::fs::write(own.join("AGENTS.md"), "Be brief.").unwrap();
        std::fs::write(own.join("oauth_creds.json"), "secret").unwrap();
        share_rules(&own, &profile);
        assert_eq!(read(profile.join("AGENTS.md")).as_deref(), Some("Be brief."));
        assert!(!profile.join("GEMINI.md").exists() && !profile.join("oauth_creds.json").exists());
        // What the user changes there is followed, and one they write in the account's folder is theirs.
        std::fs::write(own.join("AGENTS.md"), "Be thorough.").unwrap();
        std::fs::write(profile.join("GEMINI.md"), "This account's own.").unwrap();
        std::fs::write(own.join("GEMINI.md"), "For all of them.").unwrap();
        share_rules(&own, &profile);
        assert_eq!(read(profile.join("AGENTS.md")).as_deref(), Some("Be thorough."));
        assert_eq!(read(profile.join("GEMINI.md")).as_deref(), Some("This account's own."));
        // A copy the user changed in the account's folder is theirs from then on.
        std::fs::write(profile.join("AGENTS.md"), "Changed here.").unwrap();
        std::fs::write(own.join("AGENTS.md"), "Changed there.").unwrap();
        share_rules(&own, &profile);
        assert_eq!(read(profile.join("AGENTS.md")).as_deref(), Some("Changed here."));
        // A copy whose original is gone goes too; the user's own stays.
        std::fs::remove_file(profile.join("AGENTS.md")).unwrap();
        share_rules(&own, &profile);
        assert_eq!(read(profile.join("AGENTS.md")).as_deref(), Some("Changed there."));
        std::fs::remove_file(own.join("AGENTS.md")).unwrap();
        share_rules(&own, &profile);
        assert!(!profile.join("AGENTS.md").exists());
        assert_eq!(read(profile.join("GEMINI.md")).as_deref(), Some("This account's own."));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Says whether the Antigravity installed here knows the flag the app passes for an MCP server
    /// reached over HTTP. Starts the binary for its help, nothing else.
    #[test]
    #[ignore = "live: needs the Antigravity CLI installed"]
    fn live_antigravity_knows_the_flags_the_app_passes() {
        let program = sdk::find_cli().expect("agy is installed");
        let help = std::process::Command::new(program).args(["acp", "--help"]).output().expect("agy starts");
        let said = format!("{}{}", String::from_utf8_lossy(&help.stdout), String::from_utf8_lossy(&help.stderr));
        for flag in ["--gemini-dir", "--app-data-dir", "--login", "--process-per-session"] {
            eprintln!("{flag}: {}", if said.contains(flag) { "known" } else { "NOT IN ITS HELP" });
        }
    }

    #[test]
    fn the_installer_is_googles_own_and_for_every_account() {
        let installer = antigravity_install();
        assert!(installer.env.is_empty(), "installed once for every account");
        if cfg!(windows) {
            assert_eq!(installer.args[2], "irm https://antigravity.google/cli/install.ps1 | iex");
        } else {
            assert_eq!(installer.args[1], "curl -fsSL https://antigravity.google/cli/install.sh | bash");
        }
        assert_eq!(PRODUCT.known, "antigravity.json");
    }

    #[test]
    fn the_update_is_antigravitys_own_and_for_every_account() {
        // Not installed here: nothing to update, and nothing is fetched in its place.
        let Some(update) = antigravity_update() else { return };
        assert_eq!(Some(update.program), sdk::find_cli(), "the binary the user installed, as published");
        assert_eq!(update.args, ["update"]);
        assert!(update.env.is_empty(), "one binary for every account: no account's folder goes with it");
    }
}
