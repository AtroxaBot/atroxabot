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
//! Where an account's quota stands is asked of the binary too, with its own
//! `/usage` over the protocol ([`antigravity_usage`]): it asks Google with the
//! sign-in it has, no model takes a turn, and the app asks only when the user
//! looks. (`agy usage --json` would be easier to read, but knows only the
//! user's own account: for another one its sign-in would have to be copied.)
//!
//! The session runs on the engine every agent of the protocol shares
//! (`acp.rs`), whose policy answers what the agent's autonomy settles. An agent
//! on auto works in Antigravity's own `auto` mode where the session offers
//! it: Antigravity's review then lets through what it finds safe, and what
//! it still asks is the user's. Every other level keeps the session in
//! `default`, where it asks first.
//!
//! The binary unpacks itself each time it starts, which takes a while. So
//! what an account offers is asked once and kept (`antigravity.json`): a
//! session says it anew as it starts, and it is asked again only when the
//! user wants that or updated it.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use atroxabot_antigravity as sdk;
use atroxabot_cli::lock;
use serde_json::{Map, Value};

use crate::acp::{self, AUTO_MODE, AcpAgent, Opening, Product};
use crate::agent::{Agent, Autonomy};
use crate::claude::TerminalCommand;
use crate::config::{Config, Connection, McpServer, write_private};
use crate::engine::{AgentEvent, LimitWindow, Limits};
use crate::plan::{PlanCheck, PlanError};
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
/// How long it gets to say where an account's quota stands, after it unpacked itself.
const USAGE_TIMEOUT: Duration = Duration::from_secs(90);
/// Held while the binary is asked about an account: several start one Antigravity after another.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
/// Its name for the mode in which it asks before it acts.
const ASKING_MODE: &str = "default";
/// What a session that needs a sign-in is told.
pub(crate) const SIGN_IN: &str = "Antigravity is not signed in. Sign in under Settings, Providers.";
/// Antigravity's name for signing in with a Google account, which it is asked to use where a session needs one.
const SIGN_IN_METHOD: &str = "oauth-personal";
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
    if sdk::find_cli().is_none() {
        return Err(sdk::Error::NotFound);
    }
    let known = Config::dir().ok().map(|dir| dir.join(PRODUCT.known));
    let _turn = lock(&ONE_AT_A_TIME);
    if !fresh && let Some(info) = known.as_deref().and_then(|file| acp::known_info(file, &connection.id)) {
        return Ok(info);
    }
    let profile = profile(connection);
    let info = sdk::info(profile.as_deref(), asking(profile.as_deref()), INFO_TIMEOUT)?;
    if let Some(file) = &known {
        // An account that is signed out is asked again the next time.
        acp::keep_info(file, &connection.id, Some(&info).filter(|info| info.signed_in));
    }
    Ok(info)
}

/// How the binary is started only to be asked about the account whose folder is `profile`.
fn asking(profile: Option<&Path>) -> sdk::Options {
    // It leaves folders of its own where it is started: not in a project of the user's.
    let scratch = std::env::temp_dir().join("atroxabot-antigravity");
    let _ = std::fs::create_dir_all(&scratch);
    sdk::Options {
        cwd: Some(scratch),
        // An account of the app's is asked to use the sign-in it has: started as it is, Antigravity shows no
        // sign-in of its own for that. The user's own is not asked here: with no sign-in to use it would open
        // Google's page in the browser, which only something the user sent may bring about (a session does).
        authenticate: profile.map(|_| SIGN_IN_METHOD.to_owned()),
        temp: temp_root(),
        ..sdk::Options::default()
    }
}

/// Where the quota of the Antigravity account `connection` stands, as
/// Antigravity's own `/usage` says over the protocol. No model takes a turn,
/// so nothing of it is used, and the sign-in stays the binary's. It starts the
/// binary (some seconds, more where it unpacks slowly), one at a time. For
/// `local` see [`plan_usage`](crate::plan_usage). Call it off the UI thread, and only for a user
/// who looks: never on a timer.
///
/// # Errors
/// [`PlanError::Outdated`] when this Antigravity has no `/usage` for a
/// client (before 1.5.31), [`PlanError::Unknown`] when its answer is not
/// understood; otherwise it is not installed or signed in, or did not answer.
pub(crate) fn antigravity_usage(
    connection: &Connection,
    local: impl Fn(u64) -> Option<u64>,
) -> Result<PlanCheck, PlanError> {
    let _turn = lock(&ONE_AT_A_TIME);
    let profile = profile(connection);
    let answered = sdk::usage(profile.as_deref(), asking(profile.as_deref()), USAGE_TIMEOUT)
        .map_err(|error| PlanError::Failed(error.to_string()))?;
    if !answered.signed_in {
        return Err(PlanError::Failed(SIGN_IN.to_owned()));
    }
    let Some(text) = answered.text else {
        return Err(PlanError::Outdated(format!(
            "Antigravity tells an app its limits since version 1.5.31. This one is {}.",
            answered.version
        )));
    };
    match sdk::read_quota(&text, local) {
        sdk::Quota::Limits(limits) => {
            let limits = quota_limits(limits, crate::session::unix_now());
            Ok(PlanCheck::Limits { limits, complete: true })
        }
        sdk::Quota::None => Ok(PlanCheck::NoPlan),
        sdk::Quota::Unread => Err(PlanError::Unknown(format!("Antigravity {} answered: {text}", answered.version))),
    }
}

/// An account's quota at `now` as the app keeps every plan's limits: named after how long each window is and
/// the models it counts, which it is shown by (`seven_day_gemini`, "Gemini").
fn quota_limits(limits: Vec<sdk::Limit>, now: u64) -> Limits {
    let slug = |name: &str| {
        let words = name.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty());
        words.map(str::to_lowercase).collect::<Vec<_>>().join("_")
    };
    let window = |limit: sdk::Limit| {
        let models = slug(&limit.models);
        let (length, label) = match limit.window {
            sdk::Window::FiveHours => ("five_hour".to_owned(), limit.models),
            sdk::Window::Week => ("seven_day".to_owned(), limit.models),
            sdk::Window::Other(name) if models.is_empty() => (slug(&name), name),
            sdk::Window::Other(name) => (slug(&name), format!("{name}, {}", limit.models)),
        };
        let name = if models.is_empty() { length } else { format!("{length}_{models}") };
        LimitWindow { name, used: 1.0 - limit.left, resets: limit.resets.unwrap_or(0), label }
    };
    Limits { at: now, windows: limits.into_iter().map(window).collect(), ..Limits::default() }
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
    let profile = profile(connection);
    if let Some(profile) = &profile {
        let _ = std::fs::create_dir_all(profile);
        // An account of its own follows the user's own instructions for every Antigravity too.
        if let Some(own) = own_gemini() {
            share_rules(&own, profile);
        }
    }
    let (prompt, memory) = session.account_prompt(agent);
    let options = sdk::Options {
        // Antigravity's own review for an agent on auto; every other level has it ask, and the level answers.
        mode: Some(if agent.autonomy == Autonomy::Auto { AUTO_MODE } else { ASKING_MODE }.to_owned()),
        // Asked to use the sign-in it has, as Google's page on `agy acp` has a client do; the sign-in stays its own.
        authenticate: Some(SIGN_IN_METHOD.to_owned()),
        temp: temp_root(),
        ..acp::options(agent, connection, session, mcp, prompt)
    };
    // Its review is in force once it says it works in `auto`.
    let opening = Opening { memory, resume: options.resume.is_some(), reviewed: false };
    let launch = |handler| sdk::connect(profile.as_deref(), options, handler);
    acp::start(PRODUCT, agent, connection, session, opening, launch, emit)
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
        let info = sdk::info(None, options.clone(), INFO_TIMEOUT).expect("Antigravity answers");
        eprintln!("answered in {:.1?}: version {}, signed in: {}", started.elapsed(), info.version, info.signed_in);
        eprintln!("model in use: {} at {}", info.catalog.model, info.catalog.effort);
        for model in &info.catalog.models {
            let levels = info.efforts.iter().find(|(of, _)| *of == model.id).map(|(_, levels)| levels.as_slice());
            let levels: Vec<&str> = levels.unwrap_or_default().iter().map(|level| level.id.as_str()).collect();
            eprintln!("  {} ({}): {levels:?}", model.id, model.name);
        }
        let commands: Vec<&str> = info.commands.iter().map(|command| command.name.as_str()).collect();
        eprintln!("commands: {commands:?}");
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
        let info = sdk::info(None, asked, INFO_TIMEOUT).expect("Antigravity answers");
        eprintln!("with `authenticate`: signed in: {}, {} models", info.signed_in, info.catalog.models.len());
        if info.signed_in {
            eprintln!("VERDICT: agy needs `authenticate` to use the sign-in it has: the check must send it too.");
        }
    }

    /// Asks the Antigravity installed here where the quota of the user's own account stands, and prints it. No
    /// model takes a turn, so nothing of it is used, and the session it was asked in is gone afterwards.
    #[test]
    #[ignore = "live: needs the Antigravity CLI installed and signed in"]
    fn live_antigravity_says_where_the_quota_stands() {
        let started = std::time::Instant::now();
        let check = antigravity_usage(&Connection::antigravity("Antigravity"), Some).expect("Antigravity answers");
        eprintln!("answered in {:.1?}", started.elapsed());
        let PlanCheck::Limits { limits, complete } = check else { panic!("no quota: {check:?}") };
        for window in &limits.windows {
            eprintln!(
                "  {} ({}): {:.1}% used, resets {}",
                window.name,
                window.label,
                window.used * 100.0,
                window.resets
            );
        }
        assert!(complete && limits.windows.iter().any(|window| window.name == "five_hour_gemini"));
        assert!(limits.windows.iter().any(|window| window.name == "seven_day_gemini" && window.resets > limits.at));
    }

    #[test]
    fn a_quota_is_kept_by_its_window_and_its_models() {
        let limit = |models: &str, window, left| sdk::Limit { models: models.into(), window, left, resets: Some(9) };
        let kept = quota_limits(
            vec![
                limit("Gemini", sdk::Window::Week, 0.25),
                limit("Claude and GPT", sdk::Window::FiveHours, 1.0),
                limit("", sdk::Window::FiveHours, 1.0),
                limit("Gemini", sdk::Window::Other("Monthly Limit".into()), 0.0),
            ],
            5,
        );
        let windows: Vec<_> =
            kept.windows.iter().map(|w| (w.name.as_str(), w.label.as_str(), w.used, w.resets)).collect();
        assert_eq!(
            windows,
            [
                ("seven_day_gemini", "Gemini", 0.75, 9),
                ("five_hour_claude_and_gpt", "Claude and GPT", 0.0, 9),
                ("five_hour", "", 0.0, 9),
                ("monthly_limit_gemini", "Monthly Limit, Gemini", 1.0, 9),
            ]
        );
        assert_eq!((kept.at, kept.status.as_str()), (5, ""));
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
