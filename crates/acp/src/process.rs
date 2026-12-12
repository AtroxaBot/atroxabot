//! Starting an agent's binary: finding it, refusing what Windows would run through `cmd.exe`, asking its
//! version, and the temporary folder of each process.

use std::collections::HashSet;
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use atroxabot_cli::{parse_version, preview};

use crate::Error;

/// What a process's own temporary folder is called, before its number.
const RUN_PREFIX: &str = "run-";
/// How often a folder a process has left is tried to be removed, and how long between two tries: on Windows
/// what the binary started may hold its files open a while after it is gone.
const RECLAIM_TRIES: u32 = 30;
const RECLAIM_EVERY: Duration = Duration::from_secs(2);

/// The temporary folders of the processes that run now: never swept away.
static RUNNING: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

/// The temporary folder of one process of the binary, under the caller's `root`. A binary that unpacks itself
/// into its temporary folder at every start cannot take that away again when it is killed.
pub(crate) fn run_dir(root: &Path) -> io::Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    fs::create_dir_all(root)?;
    let name = format!("{RUN_PREFIX}{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let dir = root.join(name);
    // One of that name is what an earlier run with this process id left.
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir(&dir)?;
    let first = RUNNING.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_default().insert(dir.clone());
    debug_assert!(first, "every process has a folder of its own");
    sweep(root);
    Ok(dir)
}

/// Removes what earlier runs of the caller left under `root`, off this thread: a gigabyte takes a while.
fn sweep(root: &Path) {
    let root = root.to_owned();
    // Without the thread the folders stay until the next start, no worse.
    let _ = thread::Builder::new().name("acp-sweep".into()).spawn(move || {
        let Ok(entries) = fs::read_dir(&root) else { return };
        for entry in entries.flatten() {
            let (dir, name) = (entry.path(), entry.file_name());
            let ours = name.to_string_lossy().starts_with(RUN_PREFIX) && dir.is_dir();
            let running =
                RUNNING.lock().unwrap_or_else(PoisonError::into_inner).as_ref().is_some_and(|set| set.contains(&dir));
            if ours && !running {
                let _ = fs::remove_dir_all(&dir);
            }
        }
    });
}

/// Removes the temporary folder `dir` of a process that has ended, trying again for a while off this thread.
pub(crate) fn reclaim(dir: &Path) {
    let forget = |dir: &Path| {
        if let Some(running) = RUNNING.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            running.remove(dir);
        }
    };
    if fs::remove_dir_all(dir).is_ok() || !dir.exists() {
        return forget(dir);
    }
    let again = dir.to_owned();
    let spawned = thread::Builder::new().name("acp-reclaim".into()).spawn(move || {
        for _ in 0..RECLAIM_TRIES {
            thread::sleep(RECLAIM_EVERY);
            if fs::remove_dir_all(&again).is_ok() || !again.exists() {
                break;
            }
        }
        // What is left now goes with the next sweep.
        forget(&again);
    });
    if spawned.is_err() {
        forget(dir);
    }
}

/// The environment that makes `dir` a process's temporary folder.
pub(crate) fn temp_env(dir: &Path) -> Vec<(&'static str, PathBuf)> {
    let names: &[&str] = if cfg!(windows) { &["TEMP", "TMP"] } else { &["TMPDIR"] };
    names.iter().map(|name| (*name, dir.to_owned())).collect()
}

/// Finds the binary called `name` (`agy`, `grok`; `.exe` is added on Windows): in every `PATH` directory first,
/// then in `usual`, where its installer puts it, which a desktop app's `PATH` often lacks. On Windows nothing but
/// a native executable is returned. Relative directories are skipped: they would probe whatever directory the
/// process happens to be in.
#[must_use]
pub fn find_binary(name: &str, usual: Vec<PathBuf>) -> Option<PathBuf> {
    let path = env::var_os("PATH").map(|path| env::split_paths(&path).collect::<Vec<_>>()).unwrap_or_default();
    let mut dirs = path.into_iter().chain(usual).filter(|dir| dir.is_absolute());
    dirs.find_map(|dir| locate(&dir, name, cfg!(windows)))
}

/// The binary `name` that `dir` holds, if any. `windows` says whether to look for `name.exe`.
pub(crate) fn locate(dir: &Path, name: &str, windows: bool) -> Option<PathBuf> {
    let path = if windows { dir.join(format!("{name}.exe")) } else { dir.join(name) };
    path.is_file().then_some(path)
}

/// Runs `<path> --version` and returns the version number, e.g. `1.5.12`. Waits at most `timeout`.
///
/// # Errors
/// [`Error::BatchScript`] for a `.cmd`/`.bat` path on Windows, [`Error::Spawn`] when the binary cannot be started,
/// [`Error::Version`] when it does not answer in time or prints something else.
pub fn cli_version(path: &Path, timeout: Duration) -> Result<String, Error> {
    let output = run(path, &["--version"], &[], timeout)?;
    parse_version(&output).ok_or_else(|| Error::Version(format!("unexpected output {:?}", preview(&output))))
}

/// Runs `<path> <args>`, with `env` added to the inherited environment, and returns what it printed on its
/// standard output, at most 64 KiB of it. Waits at most `timeout`; what it prints after is not waited for.
///
/// # Errors
/// [`Error::BatchScript`] for a `.cmd`/`.bat` path on Windows, [`Error::Spawn`] when the binary cannot be started,
/// [`Error::Io`] when no reader thread could be started, [`Error::Version`] when it does not answer in time.
pub fn run(path: &Path, args: &[&str], env: &[(String, String)], timeout: Duration) -> Result<String, Error> {
    atroxabot_cli::run(path, args, env, timeout, 64 * 1024).map_err(Error::from_cli)
}

/// A `Command` for the binary at `path`, run directly and without a console window.
///
/// # Errors
/// [`Error::BatchScript`] for a `.cmd`/`.bat` path on Windows.
pub fn command(path: &Path) -> Result<Command, Error> {
    atroxabot_cli::command(path).map_err(Error::from_cli)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU32;

    use super::*;

    /// A fresh folder under the system's temporary one, removed when dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let name = format!("atroxabot-acp-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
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

    #[test]
    fn a_process_has_a_temporary_folder_that_goes_with_it() {
        let scratch = Scratch::new();
        let root = scratch.0.join("tmp");
        // What an earlier run left, and something that is not a process's folder.
        scratch.file("tmp/run-1-0/_MEI1/python.dll");
        scratch.file("tmp/keep/file");
        let dir = run_dir(&root).unwrap();
        assert!(dir.is_dir() && dir.starts_with(&root));
        let other = run_dir(&root).unwrap();
        assert_ne!(dir, other);
        fs::write(dir.join("unpacked"), "x").unwrap();
        // The sweep runs off this thread: it takes the leftover, and nothing of a process that runs.
        for _ in 0..200 {
            if !root.join("run-1-0").exists() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!root.join("run-1-0").exists(), "what an earlier run left is removed");
        assert!(dir.join("unpacked").exists() && other.exists() && root.join("keep").join("file").exists());
        reclaim(&dir);
        reclaim(&other);
        assert!(!dir.exists() && !other.exists());
        let names: Vec<&str> = temp_env(&dir).iter().map(|(name, _)| *name).collect();
        assert_eq!(names, if cfg!(windows) { vec!["TEMP", "TMP"] } else { vec!["TMPDIR"] });
    }

    #[test]
    fn the_binary_is_found_by_the_platforms_name_only() {
        let scratch = Scratch::new();
        let windows = scratch.file("win/agy.exe");
        scratch.file("win/agy.cmd");
        assert_eq!(locate(&scratch.0.join("win"), "agy", true), Some(windows));
        let unix = scratch.file("unix/grok");
        assert_eq!(locate(&scratch.0.join("unix"), "grok", false), Some(unix));
        // A launcher script alone is never an answer on Windows, and a folder of that name is no binary.
        scratch.file("shim/agy.cmd");
        assert_eq!(locate(&scratch.0.join("shim"), "agy", true), None);
        fs::create_dir_all(scratch.0.join("odd").join("agy")).unwrap();
        assert_eq!(locate(&scratch.0.join("odd"), "agy", false), None);
        assert_eq!(locate(&scratch.0.join("empty"), "agy", false), None);
    }

    #[cfg(windows)]
    #[test]
    fn batch_scripts_are_refused_on_windows() {
        let wait = Duration::from_secs(1);
        assert!(matches!(command(Path::new("C:\\bin\\agy.cmd")), Err(Error::BatchScript(_))));
        assert!(matches!(cli_version(Path::new("agy.bat"), wait), Err(Error::BatchScript(_))));
        assert!(command(Path::new("C:\\bin\\agy.exe")).is_ok());
    }

    #[test]
    fn a_missing_binary_is_a_spawn_error() {
        let missing = env::temp_dir().join("atroxabot-no-such-dir").join("agy.exe");
        assert!(matches!(cli_version(&missing, Duration::from_secs(1)), Err(Error::Spawn(_))));
    }
}
