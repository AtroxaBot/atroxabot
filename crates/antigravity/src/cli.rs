//! Finding the Antigravity binary and building its command line.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use atroxabot_acp::{find_binary, under};

use crate::{Error, McpTransport, Options};

/// How long `agy --version` may take: the binary unpacks itself before it answers.
const VERSION_TIMEOUT: Duration = Duration::from_secs(30);
/// The folder under an account's own that the binary keeps its sessions and settings in. It is joined to the
/// account's folder by the binary, also when given as an absolute path.
const APP_DATA: &str = "antigravity-acp";

/// The folder the binary keeps the same in by itself, in the user's own `~/.gemini`.
const OWN_APP_DATA: &str = "antigravity-cli";

/// Removes what the binary kept of the conversation `id` in an account's folder (`profile`; `None` is the
/// user's own `~/.gemini`): one this crate opened only to ask what the account offers, in which nothing was
/// said and which would otherwise sit in the account's history. Call it once the process has ended. Only what
/// carries the id in its name is removed, and an id that is not of the binary's making (a UUID) removes
/// nothing: nothing else in the folder is read or touched.
pub(crate) fn forget_conversation(profile: Option<&Path>, id: &str) {
    let made_here = id.len() == 36 && id.bytes().all(|byte| byte.is_ascii_hexdigit() || byte == b'-');
    let own = || {
        let named = env::var_os("GEMINI_HOME").filter(|home| !home.is_empty()).map(PathBuf::from);
        named.or_else(|| env::home_dir().map(|home| home.join(".gemini")))
    };
    let (true, Some(home)) = (made_here, profile.map(Path::to_path_buf).or_else(own)) else { return };
    // Another account's folder is started with the name given here; the user's own goes by either.
    let kept_in: &[&str] = if profile.is_some() { &[APP_DATA] } else { &[APP_DATA, OWN_APP_DATA] };
    for data in kept_in.iter().map(|data| home.join(data)) {
        for suffix in [".db", ".db-wal", ".db-shm", ".db-journal", ".meta"] {
            let _ = fs::remove_file(data.join("conversations").join(format!("{id}{suffix}")));
        }
        let _ = fs::remove_dir_all(data.join("brain").join(id));
        let _ = fs::remove_file(data.join("annotations").join(format!("{id}.pbtxt")));
    }
}

/// Finds the installed Antigravity binary: every `PATH` directory first, then where Google's installer puts
/// it. On Windows nothing but a native `agy.exe` is returned.
#[must_use]
pub fn find_cli() -> Option<PathBuf> {
    find_binary("agy", usual_dirs())
}

/// Where the installer puts `agy` besides `PATH`, which a desktop app often gets only the system's part of.
fn usual_dirs() -> Vec<PathBuf> {
    let home = |relative: &str| under(env::home_dir(), relative);
    let dirs = if cfg!(windows) {
        vec![under(env::var_os("LOCALAPPDATA").map(PathBuf::from), "agy/bin"), home(".local/bin")]
    } else {
        vec![home(".local/bin"), Some(PathBuf::from("/usr/local/bin")), Some(PathBuf::from("/opt/homebrew/bin"))]
    };
    dirs.into_iter().flatten().collect()
}

/// Runs `agy --version` and returns the version number, e.g. `1.5.12`. Waits at most half a minute.
///
/// # Errors
/// [`Error::BatchScript`] for a `.cmd`/`.bat` path on Windows, [`Error::Spawn`] when the binary cannot be started,
/// [`Error::Version`] when it does not answer in time or prints something else.
pub fn cli_version(path: &Path) -> Result<String, Error> {
    atroxabot_acp::cli_version(path, VERSION_TIMEOUT)
}

/// The arguments that select another account's folder: where the binary keeps that account's sign-in, settings
/// and conversations, instead of the user's own `~/.gemini`.
fn profile_args(profile: Option<&Path>) -> Vec<OsString> {
    let Some(profile) = profile else { return Vec::new() };
    vec!["--gemini-dir".into(), profile.into(), "--app-data-dir".into(), APP_DATA.into()]
}

/// The environment that goes with another account's folder (`profile`), on top of the inherited one.
///
/// The binary keeps the Google sign-in of every folder in one entry of the system's keyring, so that two
/// accounts would be one. Only when it takes itself to be reached over SSH does it keep the sign-in in the
/// account's own folder, and sign in by a code pasted into the terminal; `SSH_CONNECTION` says so (the user's
/// own, where there is one). The sign-in itself stays the binary's: nothing here reads or writes it.
#[must_use]
pub fn profile_env(profile: &Path) -> Vec<(String, String)> {
    let ssh = env::var("SSH_CONNECTION").ok().filter(|value| !value.is_empty());
    vec![
        ("GEMINI_HOME".to_owned(), profile.to_string_lossy().into_owned()),
        // What older releases went by for the same.
        ("AGY_ACP_FORCE_FILE_STORAGE".to_owned(), "1".to_owned()),
        ("SSH_CONNECTION".to_owned(), ssh.unwrap_or_else(|| "127.0.0.1 0 127.0.0.1 0".to_owned())),
    ]
}

/// The binary's arguments for signing in: `agy acp --login` prints a link to Google, reads the code its page
/// shows, keeps the sign-in and exits. It is the caller's to run in a terminal the user sees, with
/// [`profile_env`] for another account's folder.
#[must_use]
pub fn login_args(profile: Option<&Path>) -> Vec<OsString> {
    let mut args = vec![OsString::from("acp")];
    args.extend(profile_args(profile));
    args.push("--login".into());
    args
}

/// The binary's arguments for `options`: the `acp` subcommand, which talks over its standard streams, and the
/// account's folder.
pub(crate) fn build_args(options: &Options) -> Vec<OsString> {
    let mut args = vec![OsString::from("acp")];
    args.extend(profile_args(options.profile.as_deref()));
    // The binary serves an MCP server over HTTP only from a worker of the session's own.
    if options.mcp_servers.iter().any(|server| matches!(server.transport, McpTransport::Http { .. })) {
        args.push("--process-per-session".into());
    }
    args
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;
    use crate::McpServer;

    /// A fresh folder under the system's temporary one, removed when dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let name = format!("atroxabot-agy-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
            let path = env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        /// Creates the file `relative` (and its folders) and returns its path.
        fn file(&self, relative: &str) -> PathBuf {
            let mut path = self.0.clone();
            path.extend(relative.split('/'));
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "x").unwrap();
            path
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn strings(args: &[OsString]) -> Vec<String> {
        args.iter().map(|arg| arg.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn default_options_are_the_bare_subcommand() {
        assert_eq!(strings(&build_args(&Options::default())), ["acp"]);
    }

    #[test]
    fn another_account_is_a_folder_of_its_own() {
        let profile = PathBuf::from("/accounts/two");
        let options = Options { profile: Some(profile.clone()), ..Options::default() };
        assert_eq!(
            strings(&build_args(&options)),
            ["acp", "--gemini-dir", "/accounts/two", "--app-data-dir", "antigravity-acp"]
        );
        assert_eq!(
            strings(&login_args(Some(&profile))),
            ["acp", "--gemini-dir", "/accounts/two", "--app-data-dir", "antigravity-acp", "--login"]
        );
        assert_eq!(strings(&login_args(None)), ["acp", "--login"]);
        let env = profile_env(&profile);
        assert!(env.contains(&("GEMINI_HOME".to_owned(), "/accounts/two".to_owned())));
        assert!(env.iter().any(|(key, value)| key == "SSH_CONNECTION" && !value.is_empty()));
    }

    #[test]
    fn an_http_mcp_server_asks_for_a_worker_per_session() {
        let http = McpTransport::Http { url: "http://127.0.0.1:1/mcp".into(), headers: Vec::new() };
        let stdio = McpTransport::Stdio { command: "server".into(), args: Vec::new(), env: Vec::new() };
        let with = |transport| Options {
            mcp_servers: vec![McpServer { name: "tools".into(), transport }],
            ..Options::default()
        };
        assert_eq!(strings(&build_args(&with(http))), ["acp", "--process-per-session"]);
        assert_eq!(strings(&build_args(&with(stdio))), ["acp"]);
    }

    #[test]
    fn only_the_conversation_asked_about_is_forgotten() {
        let (asked, other) = ("0b6f1c2e-5a3d-4c8e-9f10-2b7a6d4e1c90", "9a1b2c3d-4e5f-4a6b-8c7d-0e1f2a3b4c5d");
        let scratch = Scratch::new();
        let of = |id: &str| {
            let files = [".db", ".db-wal", ".meta"].map(|suffix| format!("antigravity-acp/conversations/{id}{suffix}"));
            let mut kept: Vec<PathBuf> = files.iter().map(|file| scratch.file(file)).collect();
            kept.push(scratch.file(&format!("antigravity-acp/brain/{id}/plan.md")));
            kept.push(scratch.file(&format!("antigravity-acp/annotations/{id}.pbtxt")));
            kept
        };
        let (gone, stays) = (of(asked), of(other));
        let sign_in = scratch.file("antigravity-acp/acp_token.json");
        // A name that could lead elsewhere removes nothing.
        forget_conversation(Some(&scratch.0), "../../antigravity-acp/acp_token.json/..");
        forget_conversation(Some(&scratch.0), "");
        assert!(gone.iter().chain(&stays).all(|file| file.exists()));
        forget_conversation(Some(&scratch.0), asked);
        assert!(gone.iter().all(|file| !file.exists()), "what the check left is gone");
        assert!(stays.iter().all(|file| file.exists()) && sign_in.exists(), "and nothing else");
    }

    #[test]
    fn a_missing_binary_is_a_spawn_error() {
        let missing = env::temp_dir().join("atroxabot-no-such-dir").join("agy.exe");
        assert!(matches!(cli_version(&missing), Err(Error::Spawn(_))));
    }
}
