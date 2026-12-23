//! What the transports that drive an installed agent CLI share, whatever protocol each speaks with its binary
//! (`atroxabot-claude-agent`, `atroxabot-codex`, `atroxabot-acp`): starting the binary exactly as published,
//! never through `cmd.exe`, and asking it something on its command line ([`command`], [`spawn`], [`run`]); writing to a
//! running one, reading its lines and ending it ([`send`], [`read_line`], [`stop`], [`reap`]); and saying why
//! it stopped, from the end of what it wrote to its standard error ([`keep_said`], [`exit_error`]). It also
//! holds the name the client goes by ([`CLIENT_NAME`]), and the few helpers every crate over it wants, such
//! as reading fields of JSON that may not be there ([`json`]).
//!
//! Nothing here knows a protocol or a binary by name. Each transport has an `Error` of its own, which it makes
//! from this crate's [`Error`].
//!
//! Blocking I/O and std threads only; the only dependency is `serde_json`.

pub mod json;
mod launch;
mod process;
mod start;
mod stderr;

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

pub use launch::{command, no_window, parse_version, preview, run, under};
pub use process::{Line, base64, dismiss, lock, read_line, reap, send, stop, write_line};
pub use start::{on_start, spawn};
pub use stderr::{exit_error, keep_said, strip_ansi};

/// The name a transport gives its binary for this client.
pub const CLIENT_NAME: &str = "atroxabot";
/// The client's name for display.
pub const CLIENT_TITLE: &str = "AtroxaBot";
/// JSON-RPC's code for a method the receiver does not have.
pub const METHOD_NOT_FOUND: i64 = -32601;
/// JSON-RPC's code for a failure inside the receiver.
pub const INTERNAL_ERROR: i64 = -32603;

/// Why a binary could not be started, asked or written to.
#[derive(Debug)]
pub enum Error {
    /// The path names a `.cmd`/`.bat` script. Windows runs those through `cmd.exe`, which cannot be given
    /// arguments safely, so only a native executable is run.
    BatchScript(PathBuf),
    /// The binary could not be started.
    Spawn(io::Error),
    /// Writing to the binary, or starting a reader thread, failed.
    Io(io::Error),
    /// The binary's input is closed.
    Closed,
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
            Self::Closed => f.write_str("the binary's input is closed"),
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
