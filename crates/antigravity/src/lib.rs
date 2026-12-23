//! The transport that drives the user's installed Antigravity CLI (`agy`) through `agy acp`.
//!
//! [`connect`] starts the Antigravity binary the user has installed, exactly as published, and talks to it in
//! the Agent Client Protocol (the `atroxabot-acp` crate). This crate knows
//! what is Antigravity's own: where Google's installer puts `agy`, its command line, and the folder of each
//! account.
//!
//! The crate never sees a credential: the binary inherits the parent environment and
//! is signed in however the user set it up with `agy`. When the binary says a sign-in is needed it is asked
//! to use the one it has, where the caller allows that ([`Options::authenticate`]), and otherwise the session
//! ends with [`Event::SignInRequired`]; signing in is `agy acp --login` ([`login_args`]) and updating
//! `agy update` ([`update_args`]), each started by the caller in a terminal the user sees.
//!
//! Blocking I/O and std threads only.

mod cli;
mod usage;

use std::path::{Path, PathBuf};
use std::time::Duration;

use atroxabot_acp::Dialect;
pub use atroxabot_acp::{Answered, Error, Event, Info, Options, Session};
pub use cli::{find_cli, login_args, profile_env, update_args};
pub use usage::{Limit, Quota, Window, read_quota};

/// `options` with what is Antigravity's own filled in: the binary (`program`), its arguments, and the folder
/// of the account.
fn launch(program: PathBuf, profile: Option<&Path>, options: Options) -> Options {
    Options {
        dialect: Dialect::Antigravity,
        program,
        args: cli::build_args(profile, &options.mcp_servers),
        env: profile.map(profile_env).unwrap_or_default(),
        ..options
    }
}

/// Starts the Antigravity binary for the account whose folder is `profile` (`None`: the user's own `~/.gemini`) as
/// `options` say, and returns at once; the handshake and the opening of the
/// session happen on the reader thread, and end in an [`Event::Ready`]. The binary unpacks itself each time it
/// starts, which can take a minute. See [`Session::connect`] for `on_event`.
///
/// # Errors
/// [`Error::NotFound`] when no binary is found, and what [`Session::connect`] fails with.
pub fn connect(
    profile: Option<&Path>,
    options: Options,
    on_event: impl FnMut(Event) + Send + 'static,
) -> Result<Session, Error> {
    Session::connect(&launch(find_cli().ok_or(Error::NotFound)?, profile, options), on_event)
}

/// What Antigravity offers for the account whose folder is `profile` (`None`: the user's own): its models, how hard each can think and the commands it takes.
/// Starts the binary, opens a session in [`Options::cwd`] without sending it a message, so nothing of the
/// account's quota is used, and ends it; what the binary kept of that empty session is removed again. The
/// binary makes `.gemini` and `.agents` folders in the working directory: give it a folder of no account.
/// Waits at most `timeout` in all; the binary alone can take a minute to start.
///
/// # Errors
/// The binary could not be started ([`Error::NotFound`], [`Error::BatchScript`], [`Error::InvalidOption`],
/// [`Error::Spawn`], [`Error::Io`]), or ended first, refused or did not answer in time ([`Error::NoInfo`]). An
/// account that is not signed in is no error: [`Info::signed_in`] says so.
pub fn info(profile: Option<&Path>, options: Options, timeout: Duration) -> Result<Info, Error> {
    let options = launch(find_cli().ok_or(Error::NotFound)?, profile, options);
    let (info, opened) = atroxabot_acp::info(&options, timeout)?;
    if let Some(session) = opened {
        cli::forget_conversation(profile, &session);
    }
    Ok(info)
}

/// What Antigravity's own `/usage` answers for the account whose folder is `profile` (`None`: the user's own):
/// where its quota stands, for [`read_quota`]. The binary asks Google with its own sign-in and no model takes a
/// turn, so nothing of the quota is used. It is asked in a session opened for it alone, which is removed again
/// like that of [`info`]; a binary that does not offer the command is not sent it ([`Answered::text`] is `None`).
/// Waits at most `timeout` in all.
///
/// # Errors
/// As [`info`]. An account that is not signed in is no error: [`Answered::signed_in`] says so.
pub fn usage(profile: Option<&Path>, options: Options, timeout: Duration) -> Result<Answered, Error> {
    let mut options = launch(find_cli().ok_or(Error::NotFound)?, profile, options);
    // It writes times by the computer's clock: in UTC they can be told anywhere. Windows has no such setting.
    if !cfg!(windows) {
        options.env.push(("TZ".to_owned(), "UTC".to_owned()));
    }
    let (answered, opened) = atroxabot_acp::command(&options, "usage", timeout)?;
    if let Some(session) = opened {
        cli::forget_conversation(profile, &session);
    }
    Ok(answered)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launch_names_the_binary_and_the_account() {
        let options = Options { model: Some("flash".into()), ..Options::default() };
        let launch = launch(PathBuf::from("/bin/agy"), Some(Path::new("/accounts/two")), options);
        assert_eq!(launch.dialect, Dialect::Antigravity);
        assert_eq!(launch.program, PathBuf::from("/bin/agy"));
        assert_eq!(launch.args[..3], ["acp", "--gemini-dir", "/accounts/two"]);
        assert!(launch.env.iter().any(|(key, value)| key == "GEMINI_HOME" && value == "/accounts/two"));
        assert_eq!(launch.model.as_deref(), Some("flash"));
    }
}
