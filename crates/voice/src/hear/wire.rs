//! What the app and the process that hears say to each other, over the process's standard input and output.
//!
//! Every message is a letter, the length of what follows (four bytes, little-endian) and that many bytes:
//! JSON, but for sound ([`AUDIO`]), which is samples of 16 bits, little-endian.

use std::io::{self, Read, Write};

/// App: load this model. JSON.
pub(super) const LOAD: u8 = b'L';
/// App: somebody begins to speak. JSON.
pub(super) const BEGIN: u8 = b'B';
/// App: what they say, 16 kHz mono.
pub(super) const AUDIO: u8 = b'A';
/// App: they are done; say what it was.
pub(super) const END: u8 = b'E';
/// App: forget what they said.
pub(super) const CANCEL: u8 = b'X';
/// Engine: the model is ready. JSON.
pub(super) const READY: u8 = b'R';
/// Engine: what was said so far. JSON.
pub(super) const PARTIAL: u8 = b'P';
/// Engine: what was said. JSON.
pub(super) const DONE: u8 = b'D';
/// Engine: it did not work, and why. JSON.
pub(super) const FAILED: u8 = b'F';

/// The longest message that is taken: far more than a chunk of sound or a text ever is.
const MOST: usize = 64 * 1024 * 1024;

/// Writes one message.
pub(super) fn write(to: &mut impl Write, kind: u8, body: &[u8]) -> io::Result<()> {
    let length = u32::try_from(body.len()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut message = Vec::with_capacity(body.len() + 5);
    message.push(kind);
    message.extend_from_slice(&length.to_le_bytes());
    message.extend_from_slice(body);
    to.write_all(&message)?;
    to.flush()
}

/// Reads one message; `None` when the other side closed.
pub(super) fn read(from: &mut impl Read) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut head = [0; 5];
    match from.read(&mut head[..1]) {
        Ok(0) => return Ok(None),
        Ok(_) => from.read_exact(&mut head[1..])?,
        Err(e) if e.kind() == io::ErrorKind::Interrupted => return read(from),
        Err(e) => return Err(e),
    }
    let length = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if length > MOST {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "a message too long to be one"));
    }
    let mut body = vec![0; length];
    from.read_exact(&mut body)?;
    Ok(Some((head[0], body)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_come_out_as_they_went_in() {
        let mut pipe = Vec::new();
        write(&mut pipe, AUDIO, &[1, 2, 3]).unwrap();
        write(&mut pipe, END, &[]).unwrap();
        let mut pipe = &pipe[..];
        assert_eq!(read(&mut pipe).unwrap(), Some((AUDIO, vec![1, 2, 3])));
        assert_eq!(read(&mut pipe).unwrap(), Some((END, vec![])));
        assert_eq!(read(&mut pipe).unwrap(), None);
    }

    #[test]
    fn a_message_cut_off_or_too_long_is_an_error() {
        assert!(read(&mut &b"A\x05\x00"[..]).is_err());
        assert!(read(&mut &b"A\x05\x00\x00\x00ab"[..]).is_err());
        assert!(read(&mut &b"A\xff\xff\xff\xff"[..]).is_err(), "and nothing that large is set aside");
    }
}
