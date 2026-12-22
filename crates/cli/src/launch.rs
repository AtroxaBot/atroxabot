//! Starting a binary: refusing what Windows would run through `cmd.exe`, and asking it something on its
//! command line.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use crate::Error;

/// `relative` (folders split by `/`) under `base`, when there is a base.
#[must_use]
pub fn under(base: Option<PathBuf>, relative: &str) -> Option<PathBuf> {
    base.map(|mut path| {
        path.extend(relative.split('/'));
        path
    })
}

/// Runs `<path> <args>`, with `env` added to the inherited environment, and returns what it printed on its
/// standard output, at most `limit` bytes of it. Waits at most `timeout`; what it prints after is not waited for.
///
/// # Errors
/// [`Error::BatchScript`] for a `.cmd`/`.bat` path on Windows, [`Error::Spawn`] when the binary cannot be started,
/// [`Error::Io`] when no reader thread could be started, [`Error::Timeout`] when it does not answer in time.
pub fn run(
    path: &Path,
    args: &[&str],
    env: &[(String, String)],
    timeout: Duration,
    limit: u64,
) -> Result<String, Error> {
    let mut child = command(path)?
        .args(args)
        .envs(env.iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(Error::Spawn)?;
    let stdout = child.stdout.take();
    let (sender, receiver) = mpsc::channel();
    // A thread, so that a binary that hangs (or a grandchild holding the pipe) cannot block the caller.
    let reader = thread::Builder::new().name("cli-run".into()).spawn(move || {
        let mut output = String::new();
        if let Some(stdout) = stdout {
            let _ = stdout.take(limit).read_to_string(&mut output);
        }
        let _ = sender.send(output);
    });
    let output = receiver.recv_timeout(timeout);
    let _ = child.kill();
    let _ = child.wait();
    reader.map_err(Error::Io)?;
    output.map_err(|_| Error::Timeout(timeout))
}

/// The `major.minor.patch` in `text`, such as `agy 1.5.12`, `codex-cli 0.167.1` or the `1.5.12-rc.1` a
/// handshake reports: the first word that starts with a digit.
#[must_use]
pub fn parse_version(text: &str) -> Option<String> {
    let word = text.split_whitespace().find(|word| word.starts_with(|c: char| c.is_ascii_digit()))?;
    let token = word.split(|c: char| !(c.is_ascii_digit() || c == '.')).next()?;
    let mut parts = token.split('.');
    let (major, minor, patch) = (parts.next()?, parts.next()?, parts.next()?);
    (!major.is_empty() && !minor.is_empty() && !patch.is_empty()).then(|| format!("{major}.{minor}.{patch}"))
}

/// The first 200 characters of `text`, for error messages.
#[must_use]
pub fn preview(text: &str) -> String {
    text.chars().take(200).collect()
}

/// A `Command` for the binary at `path`, run directly and without a console window.
///
/// # Errors
/// [`Error::BatchScript`] for a `.cmd`/`.bat` path on Windows.
pub fn command(path: &Path) -> Result<Command, Error> {
    if cfg!(windows) && is_batch_script(&path.to_string_lossy()) {
        return Err(Error::BatchScript(path.to_owned()));
    }
    let mut command = Command::new(path);
    no_window(&mut command);
    Ok(command)
}

/// Has `command` open no console window, which a console program started by a GUI app would flash (Windows
/// only).
pub fn no_window(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Whether any component of `path` names a `.bat`/`.cmd` script, as Windows would resolve it (trailing dots and
/// spaces stripped, drive prefixes and stream names split off). Windows runs those through `cmd.exe`, which
/// re-parses the command line, so arguments could inject commands.
fn is_batch_script(path: &str) -> bool {
    path.split(['/', '\\']).flat_map(|component| component.split(':')).any(|segment| {
        // Not `Path::extension`: Windows counts a bare `.cmd` as a batch script, `Path` sees no extension in it.
        let extension = segment.trim_end_matches(['.', ' ']).rsplit_once('.').map(|(_, extension)| extension);
        extension.is_some_and(|extension| ["bat", "cmd"].iter().any(|batch| extension.eq_ignore_ascii_case(batch)))
    })
}

#[cfg(test)]
mod tests {
    use std::env;

    use super::*;

    #[test]
    fn a_folder_is_under_a_base_only_when_there_is_one() {
        assert_eq!(under(Some(PathBuf::from("/home/u")), ".grok/bin"), Some(PathBuf::from("/home/u/.grok/bin")));
        assert_eq!(under(None, ".grok/bin"), None);
    }

    #[cfg(windows)]
    #[test]
    fn batch_scripts_are_refused_on_windows() {
        let wait = Duration::from_secs(1);
        assert!(matches!(command(Path::new("C:\\npm\\claude.cmd")), Err(Error::BatchScript(_))));
        assert!(matches!(run(Path::new("claude.bat"), &["--version"], &[], wait, 4096), Err(Error::BatchScript(_))));
        assert!(command(Path::new("C:\\bin\\claude.exe")).is_ok());
    }

    #[test]
    fn batch_scripts_are_recognised_however_they_are_spelled() {
        for script in [
            "claude.cmd",
            "C:\\x\\claude.CMD",
            "a/claude.bat",
            "claude.cmd. ",
            "claude.cmd:stream",
            "C:claude.bat",
            ".cmd",
        ] {
            assert!(is_batch_script(script), "{script}");
        }
        assert!(is_batch_script("claude.cmd\\...\\.."), "a batch component anywhere counts");
        for native in ["claude.exe", "C:\\Users\\cmd\\claude.exe", "/usr/local/bin/claude", "claude.cmdx"] {
            assert!(!is_batch_script(native), "{native}");
        }
    }

    #[test]
    fn versions_are_parsed_strictly() {
        for (text, version) in [
            ("codex-cli 0.167.1\n", "0.167.1"),
            ("codex-cli 0.168.0-alpha.3", "0.168.0"),
            ("10.0.1", "10.0.1"),
            ("agy 1.5.12\n", "1.5.12"),
            ("1.6.0-rc.2", "1.6.0"),
            ("Antigravity CLI version 10.0.1 (abc)", "10.0.1"),
            ("grok 2.0.3 (unified)", "2.0.3"),
        ] {
            assert_eq!(parse_version(text).as_deref(), Some(version), "{text}");
        }
        for bad in ["", "codex-cli", "codex-cli 0.167", "codex 1..3", "v2.1.3", "agy", "agy 1.5", "agy 1..3", "unknown"]
        {
            assert_eq!(parse_version(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_missing_binary_is_a_spawn_error() {
        let missing = env::temp_dir().join("atroxabot-no-such-dir").join("agy.exe");
        assert!(matches!(run(&missing, &["--version"], &[], Duration::from_secs(1), 4096), Err(Error::Spawn(_))));
    }

    #[test]
    fn what_a_binary_prints_is_read_up_to_the_limit() {
        // The test binary itself, asked for the names of its tests.
        let binary = env::current_exe().unwrap();
        let wait = Duration::from_secs(60);
        let whole = run(&binary, &["--list"], &[], wait, 64 * 1024).unwrap();
        assert!(whole.contains("what_a_binary_prints_is_read_up_to_the_limit"), "{whole}");
        assert_eq!(run(&binary, &["--list"], &[], wait, 8).unwrap(), whole[..8]);
    }
}
