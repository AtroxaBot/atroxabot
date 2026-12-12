//! What a binary writes to its standard error: the end of it is kept, to say why the binary stopped.

use std::collections::VecDeque;
use std::sync::Mutex;

use crate::process::lock;

/// How many of the binary's last stderr lines are kept to explain an exit.
const SAID_LINES: usize = 40;
/// Longest stderr line kept, in bytes; the rest of a longer one is dropped.
const SAID_LINE: usize = 400;

/// Keeps `line` among the last `SAID_LINES` of `said`, cut to `SAID_LINE` bytes.
pub fn keep_said(said: &mut VecDeque<String>, line: &str) {
    let mut end = line.len().min(SAID_LINE);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    if said.len() == SAID_LINES {
        said.pop_front();
    }
    said.push_back(line.get(..end).unwrap_or_default().to_owned());
}

/// What the binary said about why it stopped: the last of its stderr lines that names an error, else its last
/// line. A line that starts with one of `untelling` explains nothing: a frame of a stack trace (`at …`), the
/// runtime's own banner (`Bun v1.2 (…)`).
fn explanation<'a>(said: &'a VecDeque<String>, untelling: &[&str]) -> Option<&'a str> {
    let telling = |line: &&String| {
        let line = line.trim();
        !line.is_empty() && !untelling.iter().any(|start| line.starts_with(start))
    };
    let names_error = |line: &&String| {
        let lower = line.to_ascii_lowercase();
        ["error", "exception", "panic", "fatal"].iter().any(|word| lower.contains(word))
    };
    let mut lines = said.iter().rev().filter(telling);
    let last = lines.clone().next();
    lines.find(names_error).or(last).map(|line| line.trim())
}

/// Why a binary that has ended did so, for the event that reports its end; `None` when it exited with code
/// zero. `name` is what the binary is called there (`the Codex binary`), `pipe_error` what reading its output
/// failed with when that is what ended it, `exit_code` is `None` when a signal ended it, and `said` is what
/// [`keep_said`] kept, of which a line that starts with one of `untelling` explains nothing (a frame of a stack
/// trace, the runtime's own banner).
pub fn exit_error(
    name: &str,
    pipe_error: Option<String>,
    exit_code: Option<i32>,
    said: &Mutex<VecDeque<String>>,
    untelling: &[&str],
) -> Option<String> {
    pipe_error.map(|error| format!("reading from {name} failed: {error}")).or_else(|| match exit_code {
        Some(0) => None,
        Some(code) => Some(match explanation(&lock(said), untelling) {
            Some(said) => format!("{name} exited with code {code} ({said})"),
            None => format!("{name} exited with code {code}"),
        }),
        None => Some(format!("{name} was terminated by a signal")),
    })
}

/// `line` without the escape sequences that colour a terminal, which the binary's log lines carry.
#[must_use]
pub fn strip_ansi(line: &str) -> String {
    let mut plain = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            plain.push(c);
        } else if chars.next() == Some('[') {
            // A control sequence runs up to its final byte, a letter or the like.
            chars.by_ref().find(|c| ('\u{40}'..='\u{7e}').contains(c));
        }
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a JavaScript runtime and what a Python or Go one write that explains nothing.
    const SCRIPT: [&str; 3] = ["at ", "Bun v", "Node.js v"];
    const TRACE: [&str; 3] = ["at ", "File \"", "goroutine "];

    #[test]
    fn an_exit_is_explained_by_the_error_line_not_the_stack_or_banner() {
        let mut said = VecDeque::new();
        for line in [
            "starting",
            "TypeError: undefined is not an object",
            "    at run (main.js:1:2)",
            "",
            "Bun v1.3.1 (Windows x64)",
        ] {
            keep_said(&mut said, line);
        }
        assert_eq!(explanation(&said, &SCRIPT), Some("TypeError: undefined is not an object"));
        let mut said = VecDeque::new();
        for line in ["starting", "RuntimeError: no route to host", "  File \"main.py\", line 3", "    at run (x:1)", ""]
        {
            keep_said(&mut said, line);
        }
        assert_eq!(explanation(&said, &TRACE), Some("RuntimeError: no route to host"));
        let mut quiet = VecDeque::new();
        keep_said(&mut quiet, "shutting down");
        assert_eq!(explanation(&quiet, &SCRIPT), Some("shutting down"));
        // What explains nothing is the caller's to say.
        keep_said(&mut quiet, "Bun v1.3.1 (Windows x64)");
        assert_eq!(explanation(&quiet, &SCRIPT), Some("shutting down"));
        assert_eq!(explanation(&quiet, &TRACE), Some("Bun v1.3.1 (Windows x64)"));
        assert_eq!(explanation(&VecDeque::new(), &SCRIPT), None);
    }

    #[test]
    fn an_exit_is_told_with_what_the_binary_said() {
        let said = Mutex::new(VecDeque::new());
        let told = |pipe_error: Option<&str>, exit_code| {
            exit_error("the Codex binary", pipe_error.map(str::to_owned), exit_code, &said, &SCRIPT)
        };
        assert_eq!(told(None, Some(0)), None);
        assert_eq!(told(None, Some(3)).as_deref(), Some("the Codex binary exited with code 3"));
        assert_eq!(told(None, None).as_deref(), Some("the Codex binary was terminated by a signal"));
        keep_said(&mut lock(&said), "error: no such file");
        keep_said(&mut lock(&said), "    at main (x.js:1:1)");
        assert_eq!(told(None, Some(0)), None);
        assert_eq!(told(None, Some(3)).as_deref(), Some("the Codex binary exited with code 3 (error: no such file)"));
        assert_eq!(told(None, None).as_deref(), Some("the Codex binary was terminated by a signal"));
        let broken = Some("reading from the Codex binary failed: broken pipe");
        assert_eq!(told(Some("broken pipe"), Some(0)).as_deref(), broken);
        assert_eq!(told(Some("broken pipe"), None).as_deref(), broken);
    }

    #[test]
    fn only_the_end_of_stderr_is_kept_and_long_lines_are_cut_whole_characters() {
        let mut said = VecDeque::new();
        for n in 0..SAID_LINES + 5 {
            keep_said(&mut said, &format!("line {n}"));
        }
        assert_eq!(said.len(), SAID_LINES);
        assert_eq!(said.front().map(String::as_str), Some("line 5"));
        keep_said(&mut said, &"é".repeat(SAID_LINE));
        assert_eq!(said.back().map(String::len), Some(SAID_LINE));
    }

    #[test]
    fn colours_are_stripped_from_log_lines() {
        let line = "\u{1b}[2m2026-11-11T17:05:14Z\u{1b}[0m \u{1b}[31mERROR\u{1b}[0m failed to connect";
        assert_eq!(strip_ansi(line), "2026-11-11T17:05:14Z ERROR failed to connect");
        assert_eq!(strip_ansi("plain [text]"), "plain [text]");
        assert_eq!(strip_ansi("cut \u{1b}[3"), "cut ");
        assert_eq!(strip_ansi("lone \u{1b}"), "lone ");
        assert_eq!(strip_ansi("\u{1b}Mnext"), "next");
    }
}
