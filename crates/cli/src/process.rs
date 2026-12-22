//! A running binary: what is written to its input, the lines it writes, and its end.

use std::fmt;
use std::io::{self, BufRead, Read, Write};
use std::process::{Child, ChildStdin};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::thread;
use std::time::{Duration, Instant};

use crate::Error;

/// Interval for polling the process and a busy input lock.
const POLL: Duration = Duration::from_millis(20);

/// Locks `mutex`; a panic in the caller's callback must not take the session down with it.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Standard base64 with padding.
#[must_use]
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let group = chunk.iter().fold(0_u32, |group, byte| group << 8 | u32::from(*byte)) << (8 * (3 - chunk.len()));
        for digit in 0..4 {
            let six = (group >> (18 - 6 * digit)) & 63;
            let letter = ALPHABET.get(six as usize).filter(|_| digit <= chunk.len());
            out.push(letter.map_or('=', |letter| char::from(*letter)));
        }
    }
    out
}

/// Writes one message as a line to `input` and flushes it.
///
/// # Errors
/// What the write or the flush failed with.
pub fn write_line(input: &mut impl Write, message: &impl fmt::Display) -> io::Result<()> {
    let mut line = message.to_string();
    line.push('\n');
    input.write_all(line.as_bytes()).and_then(|()| input.flush())
}

/// Writes one message as a line to the binary's input, which is closed when that fails.
///
/// # Errors
/// [`Error::Closed`] when the input is closed, [`Error::Io`] when the write fails.
pub fn send(stdin: &Mutex<Option<ChildStdin>>, message: &impl fmt::Display) -> Result<(), Error> {
    let mut guard = lock(stdin);
    let Some(stdin) = guard.as_mut() else { return Err(Error::Closed) };
    if let Err(error) = write_line(stdin, message) {
        *guard = None;
        return Err(Error::Io(error));
    }
    Ok(())
}

/// Ends the binary: closes its input, waits up to `grace` for it to exit by itself, then kills it and waits as
/// long again. Idempotent, never panics.
pub fn stop(stdin: &Mutex<Option<ChildStdin>>, child: &Mutex<Child>, grace: Duration) {
    // A writer stuck on a full pipe holds the lock; give up on it after the grace period, the kill frees it.
    let start = Instant::now();
    loop {
        match stdin.try_lock() {
            Ok(mut stdin) => *stdin = None,
            Err(TryLockError::Poisoned(poisoned)) => *poisoned.into_inner() = None,
            Err(TryLockError::WouldBlock) if start.elapsed() < grace => {
                thread::sleep(POLL);
                continue;
            }
            Err(TryLockError::WouldBlock) => {}
        }
        break;
    }
    if !wait_exit(child, grace) {
        // ponytail: std has no SIGTERM, so Unix goes from end-of-input straight to SIGKILL (on Windows
        // terminate and kill are the same call). Add a `kill -TERM` step if a build ever needs it.
        let _ = lock(child).kill();
        wait_exit(child, grace);
    }
}

/// Polls until the process has exited (or can no longer be queried); `false` when `limit` passes first.
fn wait_exit(child: &Mutex<Child>, limit: Duration) -> bool {
    let start = Instant::now();
    loop {
        if !matches!(lock(child).try_wait(), Ok(None)) {
            return true;
        }
        if start.elapsed() >= limit {
            return false;
        }
        thread::sleep(POLL);
    }
}

/// Waits for a binary whose output has ended and returns its exit code; `None` when a signal ended it.
/// `broken` says that reading its output failed: it is killed first.
pub fn reap(child: &Mutex<Child>, broken: bool) -> Option<i32> {
    if broken {
        // Without its output the process is of no use, and it may never exit by itself.
        let _ = lock(child).kill();
    }
    while !wait_exit(child, Duration::MAX) {}
    lock(child).try_wait().ok().flatten().and_then(|status| status.code())
}

/// Ends a binary that was only asked questions: closes its input, waits a second for it to exit by itself,
/// then kills it.
pub fn dismiss(child: &mut Child, stdin: &mut Option<ChildStdin>) {
    // End of input is its cue to leave; it has nothing to save, so it is not given long.
    *stdin = None;
    let start = Instant::now();
    while matches!(child.try_wait(), Ok(None)) && start.elapsed() < Duration::from_secs(1) {
        thread::sleep(POLL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// One read from a line-delimited stream.
#[derive(Debug, PartialEq)]
pub enum Line {
    /// A line, with its newline if it had one. Invalid UTF-8 is replaced, not rejected.
    Text(String),
    /// A line longer than the cap; it has been skipped.
    TooLong,
    /// End of input.
    End,
}

/// Reads one line of at most `cap` bytes (newline not counted), never buffering more than that.
///
/// # Errors
/// What reading failed with.
pub fn read_line(reader: &mut impl BufRead, cap: usize) -> io::Result<Line> {
    let mut line = Vec::new();
    let limit = u64::try_from(cap).unwrap_or(u64::MAX).saturating_add(1);
    reader.by_ref().take(limit).read_until(b'\n', &mut line)?;
    if line.is_empty() {
        return Ok(Line::End);
    }
    if line.len() <= cap || line.ends_with(b"\n") {
        let text = String::from_utf8(line);
        return Ok(Line::Text(text.unwrap_or_else(|bad| String::from_utf8_lossy(bad.as_bytes()).into_owned())));
    }
    // The rest of the line goes by without being kept.
    reader.skip_until(b'\n')?;
    Ok(Line::TooLong)
}

#[cfg(test)]
mod tests {
    use std::io::{BufReader, Cursor};

    use super::*;

    #[test]
    fn base64_pads_what_is_short_of_three_bytes() {
        for (bytes, encoded) in [
            (&b""[..], ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"foob", "Zm9vYg=="),
            (&[0xff, 0xfe, 0xfd][..], "//79"),
        ] {
            assert_eq!(base64(bytes), encoded);
        }
    }

    #[test]
    fn a_message_is_written_as_one_line() {
        let mut written = Vec::new();
        write_line(&mut written, &"{\"id\":1}").unwrap();
        write_line(&mut written, &2).unwrap();
        assert_eq!(written, b"{\"id\":1}\n2\n");
        assert!(matches!(send(&Mutex::new(None), &"late"), Err(Error::Closed)));
    }

    #[test]
    fn lines_are_capped() {
        let input = format!("short\n{}\nexact\r\n{}\nlast", "x".repeat(11), "y".repeat(5000));
        // A tiny buffer, so that both the read and the skip span several refills.
        let mut reader = BufReader::with_capacity(4, Cursor::new(input));
        let mut read = || read_line(&mut reader, 10).unwrap();
        assert_eq!(read(), Line::Text("short\n".into()));
        assert_eq!(read(), Line::TooLong);
        assert_eq!(read(), Line::Text("exact\r\n".into()));
        assert_eq!(read(), Line::TooLong);
        assert_eq!(read(), Line::Text("last".into()));
        assert_eq!(read(), Line::End);
        assert_eq!(read(), Line::End);
    }

    #[test]
    fn a_read_a_signal_interrupted_is_tried_again() {
        /// Gives its bytes four at a time, with an interruption before each read.
        struct Interrupted(Cursor<&'static [u8]>, bool);
        impl Read for Interrupted {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                self.1 = !self.1;
                if self.1 {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let room = buffer.len().min(4);
                self.0.read(&mut buffer[..room])
            }
        }
        let mut reader = BufReader::with_capacity(4, Interrupted(Cursor::new(b"0123456789abcdef\nshort\n"), false));
        assert_eq!(read_line(&mut reader, 10).unwrap(), Line::TooLong);
        assert_eq!(read_line(&mut reader, 10).unwrap(), Line::Text("short\n".into()));
    }

    #[test]
    fn a_line_of_exactly_the_cap_is_kept() {
        let mut reader = Cursor::new("0123456789\n0123456789");
        assert_eq!(read_line(&mut reader, 10).unwrap(), Line::Text("0123456789\n".into()));
        assert_eq!(read_line(&mut reader, 10).unwrap(), Line::Text("0123456789".into()));
        assert_eq!(read_line(&mut reader, 10).unwrap(), Line::End);
    }

    #[test]
    fn an_endless_line_is_dropped_without_buffering_it() {
        /// The smallest cap a transport reads with.
        const MAX_LINE: usize = 8 * 1024 * 1024;
        let mut reader = io::repeat(b'a').take(3 * MAX_LINE as u64);
        let mut reader = BufReader::new(&mut reader);
        assert_eq!(read_line(&mut reader, MAX_LINE).unwrap(), Line::TooLong);
        assert_eq!(read_line(&mut reader, MAX_LINE).unwrap(), Line::End);
    }

    #[test]
    fn invalid_utf8_is_replaced() {
        let mut reader = Cursor::new(b"{\"a\":\"\xff\"}\n".to_vec());
        assert_eq!(read_line(&mut reader, 100).unwrap(), Line::Text("{\"a\":\"\u{fffd}\"}\n".into()));
    }
}
