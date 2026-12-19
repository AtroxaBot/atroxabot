//! Streamed replies: text messages, function tools and their results, in
//! one shape for every provider, sent over the wire that provider speaks:
//! Anthropic's Messages (`messages.rs`), OpenAI's Responses (`openai.rs`)
//! or Chat Completions for every other OpenAI-compatible one
//! (`completions.rs`).

use std::io::{BufRead, Read as _};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::client::Client;
use crate::error::{Error, Result};
use crate::sse;

/// Longest SSE line accepted, in bytes; a longer one fails the stream.
const MAX_LINE: u64 = 8 << 20;
/// Most data one SSE event may carry, in bytes.
const MAX_EVENT: usize = 16 << 20;
/// How long a stream that sends nothing is waited on before `cancel` is
/// looked at again: how soon a stop ends a silent reply.
const CANCEL_POLL: Duration = Duration::from_millis(50);
/// Most tool calls one reply may make; a hostile stream can't grow past it.
pub(crate) const MAX_CALLS: usize = 64;

/// Author of a conversation turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// The human.
    User,
    /// The model.
    Assistant,
}

/// Token accounting reported when a response completes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    /// Prompt tokens, including those read from or written to the cache.
    pub input_tokens: u64,
    /// Generated tokens.
    pub output_tokens: u64,
    /// Prompt tokens read from the provider's prompt cache.
    #[serde(skip_serializing_if = "is_zero")]
    pub cached_tokens: u64,
    /// Prompt tokens written to the prompt cache.
    #[serde(skip_serializing_if = "is_zero")]
    pub cache_write_tokens: u64,
}

impl Usage {
    /// Plain input and output counts, without cache details.
    #[must_use]
    pub fn new(input_tokens: u64, output_tokens: u64) -> Self {
        Self { input_tokens, output_tokens, ..Self::default() }
    }

    /// These counts and `other`'s together.
    #[must_use]
    pub fn plus(self, other: Self) -> Self {
        Self {
            input_tokens: self.input_tokens.saturating_add(other.input_tokens),
            output_tokens: self.output_tokens.saturating_add(other.output_tokens),
            cached_tokens: self.cached_tokens.saturating_add(other.cached_tokens),
            cache_write_tokens: self.cache_write_tokens.saturating_add(other.cache_write_tokens),
        }
    }

    /// Whether nothing was counted.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self == Self::default()
    }
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde's skip_serializing_if passes a reference")]
fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// How a provider is spoken to. A reply kept as it arrived goes back only
/// over the wire it came by: each has its own shape for it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wire {
    /// Anthropic's Messages API (`/messages`); what replies saved before
    /// the wire was noted came by.
    #[default]
    Messages,
    /// Chat Completions (`/chat/completions`): OpenRouter, DeepSeek,
    /// local servers and every other OpenAI-compatible provider.
    Chat,
    /// OpenAI's own Responses API (`/responses`).
    Responses,
}

impl Wire {
    /// Whether it is [`Wire::Messages`] (which a saved reply leaves out).
    #[must_use]
    pub fn is_messages(&self) -> bool {
        *self == Self::Messages
    }
}

/// A picture a tool's result shows the model (a `read` of a PNG).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Picture {
    /// Its MIME type, e.g. `image/png`.
    pub media_type: String,
    /// Its bytes in base64.
    pub data: String,
}

/// A function call requested by the model.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCall {
    /// Identifier echoed back with the result.
    pub call_id: String,
    /// Tool name.
    pub name: String,
    /// Arguments as a JSON object in text form.
    pub arguments: String,
}

/// One item of a request's `input`.
#[derive(Debug, Clone, PartialEq)]
pub enum InputItem {
    /// A chat turn.
    Message {
        /// Its author.
        role: Role,
        /// Its text.
        text: String,
    },
    /// A tool call the model made earlier in the conversation.
    ToolCall(ToolCall),
    /// The result of running a tool call.
    ToolOutput {
        /// The call this answers.
        call_id: String,
        /// What the tool returned (or why it did not run).
        output: String,
        /// Whether the tool failed or was refused.
        is_error: bool,
        /// A picture the result shows, when it has one.
        picture: Option<Picture>,
    },
    /// A picture the user sent along with their next words.
    Image {
        /// Its MIME type, e.g. `image/png`.
        media_type: &'static str,
        /// Its bytes in base64.
        data: String,
    },
    /// A reply exactly as its wire sent it, replayed unchanged so the model
    /// keeps its reasoning: Claude's content blocks (thinking signatures,
    /// compaction blocks), a Chat Completions assistant message (with its
    /// `reasoning_content` or `reasoning_details`), or the Responses API's
    /// output items (encrypted reasoning). Only sent over the wire it came
    /// by (see [`Wire`]).
    Replay(Vec<Value>),
    /// What the model thought before the reply that follows, as the session
    /// kept it: of a reply that does not go back as it arrived (another
    /// model wrote it, or it was stopped or cut off). Only DeepSeek is sent
    /// it, which wants every reply's reasoning back (`deepseek.rs`).
    Thought(String),
}

impl InputItem {
    /// A plain-text message.
    #[must_use]
    pub fn text(role: Role, text: impl Into<String>) -> Self {
        Self::Message { role, text: text.into() }
    }
}

/// A function the model may call.
#[derive(Debug, Clone, Copy)]
pub struct ToolSpec<'a> {
    /// Name the model uses.
    pub name: &'a str,
    /// What it does, for the model.
    pub description: &'a str,
    /// JSON Schema of its arguments.
    pub parameters: &'a Value,
}

/// An incremental update from a streaming response.
#[derive(Debug, Clone, PartialEq)]
pub enum StreamEvent {
    /// A chunk of the visible answer.
    Text(String),
    /// A chunk of the model's reasoning, for servers that stream it.
    Reasoning(String),
    /// Claude ran one of Anthropic's server tools (a web search, a page
    /// fetch); nothing is asked of the caller.
    ServerTool {
        /// Tool name.
        name: String,
        /// Its arguments as JSON text.
        input: String,
    },
    /// The response finished, possibly cut short (see [`Completion::incomplete`]).
    Completed(Completion),
}

/// Final details of a finished response.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Completion {
    /// Token accounting.
    pub usage: Usage,
    /// Function calls the model wants run before it continues.
    pub tool_calls: Vec<ToolCall>,
    /// Why the response stopped early (`max_output_tokens`,
    /// `content_filter`); `None` when it finished. Tool calls of an
    /// incomplete response may have truncated arguments and must not run.
    pub incomplete: Option<String>,
    /// The reply as its wire sent it, to replay unchanged with
    /// [`InputItem::Replay`]: Claude's content blocks, a Chat Completions
    /// assistant message, or the Responses API's output items.
    pub content: Vec<Value>,
    /// Whether the server paused a long turn of its own tools: send the
    /// conversation again, with this reply, to let it go on.
    pub paused: bool,
}

/// Parameters for a single response.
#[derive(Debug, Clone, Copy)]
pub struct ResponseRequest<'a> {
    /// Model identifier.
    pub model: &'a str,
    /// System/developer instructions.
    pub instructions: &'a str,
    /// Reasoning effort (`none`, `low`, `medium`, `high`); `None` leaves it
    /// to the model.
    pub reasoning: Option<&'a str>,
    /// Conversation so far, oldest first.
    pub input: &'a [InputItem],
    /// Functions the model may call; empty for plain chat.
    pub tools: &'a [ToolSpec<'a>],
    /// Let Claude search and read the web with Anthropic's server tools.
    /// Only Messages takes it.
    pub web: bool,
    /// What names the conversation to the provider's prompt cache (the
    /// session's id): OpenRouter's `session_id`, OpenAI's
    /// `prompt_cache_key`. Anthropic needs none.
    pub cache_key: Option<&'a str>,
    /// Most tokens the reply may be, where the provider's own limit is too
    /// low to work with (DeepSeek's); `None` leaves it to the provider.
    /// Only Chat Completions takes it.
    pub max_output: Option<u64>,
}

impl Client {
    /// Streams a response, invoking `on_event` for every update.
    ///
    /// Returns `Ok(true)` when the response completed (or was cut short, see
    /// [`Completion::incomplete`]) and `Ok(false)` when `cancel` was raised or
    /// the stream ended early. `cancel` is looked at between SSE lines and,
    /// while none arrives, several times a second: a stop does not wait for
    /// a provider that says nothing.
    ///
    /// # Errors
    /// Network failures, non-success statuses, and failures reported inside
    /// the stream ([`Error::Response`]).
    pub fn stream_response(
        &self,
        request: &ResponseRequest<'_>,
        cancel: &AtomicBool,
        mut on_event: impl FnMut(StreamEvent),
    ) -> Result<bool> {
        match self.wire(request.model) {
            Wire::Messages => crate::messages::stream(self, request, cancel, &mut on_event),
            Wire::Responses => crate::openai::stream(self, request, cancel, &mut on_event),
            Wire::Chat => crate::completions::stream(self, request, cancel, &mut on_event),
        }
    }
}

/// Reads `response` as server-sent events, handing the data of each to
/// `handle` until it returns `Ok(true)`: the response is complete. Returns
/// `Ok(true)` when complete and `Ok(false)` when `cancel` was raised or the
/// stream ended first. `cancel` is looked at every [`CANCEL_POLL`], whether
/// or not a line arrives: a stream may say nothing for as long as a model
/// thinks, and a stop does not wait for it.
pub(crate) fn read_events(
    response: ureq::http::Response<ureq::Body>,
    cancel: &AtomicBool,
    mut handle: impl FnMut(&str) -> Result<bool>,
) -> Result<bool> {
    let lines = lines(response.into_body())?;
    let mut decoder = sse::Decoder::default();
    let mut ended = false;
    while !ended {
        let line = loop {
            if cancel.load(Ordering::Relaxed) {
                return Ok(false);
            }
            match lines.recv_timeout(CANCEL_POLL) {
                Ok(line) => break line?,
                Err(RecvTimeoutError::Timeout) => {}
                // Its reader is gone without a word: the stream is over.
                Err(RecvTimeoutError::Disconnected) => break None,
            }
        };
        // The trailing empty line flushes an event the server did not terminate.
        let line = line.unwrap_or_else(|| {
            ended = true;
            String::new()
        });
        let Some(data) = decoder.line(&line) else {
            if decoder.pending() > MAX_EVENT {
                return Err(too_large("event"));
            }
            continue;
        };
        if handle(&data)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The lines of `body` as [`read_line`] reads them, the last of them `None`
/// or the error that ended the stream. They are read on a thread of their
/// own, since a read cannot be given up: whoever takes the lines may stop
/// waiting for the next (and drop the receiver), and the thread then ends
/// with the read it is in, at the next line or when the connection closes
/// or times out. No line is read ahead of the one being taken.
fn lines(body: ureq::Body) -> Result<Receiver<Result<Option<String>>>> {
    let (sender, lines) = sync_channel(0);
    std::thread::Builder::new().name("reply stream".into()).spawn(move || {
        let mut reader = std::io::BufReader::new(body.into_reader());
        let mut buffer = Vec::new();
        loop {
            let line = read_line(&mut reader, &mut buffer);
            let last = !matches!(line, Ok(Some(_)));
            if sender.send(line).is_err() || last {
                break;
            }
        }
    })?;
    Ok(lines)
}

/// Reads one line (without its terminator) of at most [`MAX_LINE`] bytes
/// into `buffer`, which is reused between calls; `None` at the end of the
/// stream. Invalid UTF-8 is replaced: a line is JSON or a comment.
fn read_line(reader: &mut impl BufRead, buffer: &mut Vec<u8>) -> Result<Option<String>> {
    buffer.clear();
    let read = reader.by_ref().take(MAX_LINE + 1).read_until(b'\n', buffer)?;
    if read == 0 {
        return Ok(None);
    }
    if buffer.last() == Some(&b'\n') {
        buffer.pop();
    } else if buffer.len() as u64 > MAX_LINE {
        return Err(too_large("line"));
    }
    if buffer.last() == Some(&b'\r') {
        buffer.pop();
    }
    Ok(Some(String::from_utf8_lossy(buffer).into_owned()))
}

/// The error for a stream sending more than we accept in one `what`.
fn too_large(what: &str) -> Error {
    Error::Response {
        code: Some("stream_too_large".into()),
        message: format!("The response stream sent an oversized {what}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_bounded() {
        let mut buffer = Vec::new();
        let mut reader = std::io::Cursor::new(b"data: a\r\n\nlast".to_vec());
        assert_eq!(read_line(&mut reader, &mut buffer).unwrap().as_deref(), Some("data: a"));
        assert_eq!(read_line(&mut reader, &mut buffer).unwrap().as_deref(), Some(""));
        assert_eq!(read_line(&mut reader, &mut buffer).unwrap().as_deref(), Some("last"));
        assert_eq!(read_line(&mut reader, &mut buffer).unwrap(), None);

        let huge = vec![b'x'; usize::try_from(MAX_LINE).unwrap() + 2];
        let err = read_line(&mut std::io::Cursor::new(huge), &mut buffer).unwrap_err();
        assert!(!err.is_retryable() && err.code() == Some("stream_too_large"));
    }

    /// A provider on this computer that answers one request with the start
    /// of a stream, `sent`, and then says nothing: it hangs up when what it
    /// returns beside its address is dropped, or after three seconds.
    fn quiet_provider(sent: &'static str) -> (String, std::sync::mpsc::Sender<()>) {
        use std::io::{BufRead as _, BufReader, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/v1", listener.local_addr().unwrap());
        let (hold, hung_up) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut length = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
            reader.read_exact(&mut vec![0; length]).unwrap();
            let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
            stream.write_all(format!("{head}{sent}").as_bytes()).unwrap();
            let _ = hung_up.recv_timeout(std::time::Duration::from_secs(3));
        });
        (address, hold)
    }

    #[test]
    fn stop_ends_a_stream_that_says_nothing() {
        use std::time::{Duration, Instant};
        let (address, hold) = quiet_provider("data: one\n\n");
        let response = Client::new(&address, None).post("/chat/completions", &serde_json::json!({})).unwrap();
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let stop = std::sync::Arc::clone(&cancel);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            stop.store(true, Ordering::Relaxed);
        });
        let (started, mut events) = (Instant::now(), Vec::new());
        let done = read_events(response, &cancel, |data| {
            events.push(data.to_owned());
            Ok(false)
        });
        let took = started.elapsed();
        assert!(matches!(done, Ok(false)), "{done:?}");
        assert_eq!(events, ["one"], "what came before the silence was handed over");
        assert!(took < Duration::from_secs(1), "it waited {took:?} for a line that never came");
        drop(hold);
    }

    #[test]
    fn a_stream_that_ends_hands_over_its_last_event() {
        let (address, hold) = quiet_provider("data: one\n\ndata: tail");
        drop(hold);
        let response = Client::new(&address, None).post("/chat/completions", &serde_json::json!({})).unwrap();
        let mut events = Vec::new();
        let done = read_events(response, &AtomicBool::new(false), |data| {
            events.push(data.to_owned());
            Ok(false)
        });
        assert!(matches!(done, Ok(false)), "{done:?}");
        assert_eq!(events, ["one", "tail"], "the last one lacked its empty line");
    }
}
