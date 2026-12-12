//! What the transports that drive an installed agent CLI share, whatever protocol each speaks with its binary
//! (`atroxabot-claude-agent`, `atroxabot-codex`, `atroxabot-acp`): starting the binary exactly as published,
//! never through `cmd.exe`, and asking it something on its command line.
//!
//! Nothing here knows a protocol or a binary by name. Each transport has an `Error` of its own, which it makes
//! from this crate's [`Error`].
//!
//! Blocking I/O and std threads only; no dependencies.

mod launch;

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

pub use launch::{command, parse_version, preview, run, under};

/// Why a binary could not be started or asked.
#[derive(Debug)]
pub enum Error {
    /// The path names a `.cmd`/`.bat` script. Windows runs those through `cmd.exe`, which cannot be given
    /// arguments safely, so only a native executable is run.
    BatchScript(PathBuf),
    /// The binary could not be started.
    Spawn(io::Error),
    /// A reader thread could not be started.
    Io(io::Error),
    /// The binary did not answer within this long.
    Timeout(Duration),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BatchScript(path) => {
                write!(f, "refusing to run batch script {}: use the native executable", path.display())
            }
            Self::Spawn(error) => write!(f, "failed to start the binary: {error}"),
            Self::Io(error) => write!(f, "failed to talk to the binary: {error}"),
            Self::Timeout(limit) => write!(f, "no answer within {} seconds", limit.as_secs()),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Spawn(error) | Self::Io(error) => Some(error),
            _ => None,
        }
    }
}
