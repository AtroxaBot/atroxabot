//! Starting what an agent works with: its own process, the commands it runs, its MCP servers.

use std::io;
use std::process::{Child, Command};
use std::sync::OnceLock;

/// What stands around a start: it is given the start itself, which it does once, and answers with what came of it.
pub type Around = fn(&mut dyn FnMut() -> io::Result<Child>) -> io::Result<Child>;

static AROUND: OnceLock<Around> = OnceLock::new();

/// Has every start of [`spawn`] go through `around`, on the thread that asks for it, so that a process can be
/// held to something before its first instruction. Said once, as the app starts; what is said after that
/// changes nothing.
pub fn on_start(around: Around) {
    let _ = AROUND.set(around);
}

/// Starts `command` as part of an agent's work. Everything that runs for an agent is started here, and nothing
/// else is: the app may hold it to a part of the computer (see [`on_start`]).
///
/// # Errors
/// The program could not be started.
pub fn spawn(command: &mut Command) -> io::Result<Child> {
    let mut start = || command.spawn();
    match AROUND.get() {
        Some(around) => around(&mut start),
        None => start(),
    }
}
