//! Starting what an agent works with: its own process, the commands it runs, its MCP servers.

use std::io;
use std::process::{Child, Command};
use std::sync::OnceLock;

static TOLD: OnceLock<fn(&Child)> = OnceLock::new();

/// Has `told` hear of every process [`spawn`] starts, on the thread that started it. Said once, as the app
/// starts; what is said after that changes nothing.
pub fn on_start(told: fn(&Child)) {
    let _ = TOLD.set(told);
}

/// Starts `command` as part of an agent's work. Everything that runs for an agent is started here, and nothing
/// else is: the app may hold it to a part of the computer (see [`on_start`]).
///
/// # Errors
/// The program could not be started.
pub fn spawn(command: &mut Command) -> io::Result<Child> {
    let child = command.spawn()?;
    if let Some(told) = TOLD.get() {
        told(&child);
    }
    Ok(child)
}
