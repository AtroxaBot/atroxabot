//! The single error type used across the crate.

use std::fmt;
use std::time::Duration;

/// Convenience alias for results produced by this crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Everything that can go wrong while talking to the provider or touching
/// the local configuration.
#[derive(Debug)]
pub enum Error {
    /// The request never produced an HTTP response: DNS, TCP, TLS or a
    /// protocol-level failure.
    Transport(Box<ureq::Error>),
    /// The server answered with a non-success status code.
    Api {
        /// HTTP status code.
        status: u16,
        /// Machine-readable error code (`error.code`), when the server sent one.
        code: Option<String>,
        /// Human-readable description suitable for display.
        message: String,
        /// What the answer's headers said besides.
        told: Told,
    },
    /// A streamed response failed after it started (`response.failed` or an
    /// `error` event). The server's codes: `server_error` and
    /// `rate_limit_exceeded` are worth retrying, `context_length_exceeded`
    /// means the input must shrink, `invalid_request_error` is final.
    Response {
        /// Machine-readable error code, when the server sent one.
        code: Option<String>,
        /// Human-readable description suitable for display.
        message: String,
    },
    /// A response body could not be decoded into the expected shape.
    Decode(serde_json::Error),
    /// A filesystem operation failed.
    Io(std::io::Error),
    /// The user's home directory could not be determined.
    NoHomeDir,
    /// A file was saved by a newer version of AtroxaBot, in a format this one
    /// does not know; it is left untouched rather than rewritten.
    Newer {
        /// What the file holds, e.g. `story`.
        what: &'static str,
    },
}

/// What a server says about a failure in the headers of its answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Told {
    /// How long it asked us to wait before trying again (`Retry-After`).
    pub retry_after: Option<Duration>,
    /// Whether trying again can help (`x-should-retry`), which it knows
    /// better than the status tells.
    pub should_retry: Option<bool>,
    /// Its name for the request, which its support asks for.
    pub request_id: Option<String>,
}

impl Error {
    /// The machine-readable API error code, if any.
    #[must_use]
    pub fn code(&self) -> Option<&str> {
        match self {
            Self::Api { code, .. } | Self::Response { code, .. } => code.as_deref(),
            _ => None,
        }
    }

    /// Whether trying the same request again later may succeed: network
    /// failures, dropped connections, rate limits, server errors, and
    /// whatever the server itself says of it (`x-should-retry`). TLS,
    /// certificate, proxy and malformed-URL failures are final: retrying
    /// cannot fix them.
    #[must_use]
    pub fn is_retryable(&self) -> bool {
        use std::io::ErrorKind;
        match self {
            Self::Transport(e) => matches!(
                **e,
                ureq::Error::Timeout(_)
                    | ureq::Error::HostNotFound
                    | ureq::Error::ConnectionFailed
                    | ureq::Error::Protocol(_)
                    | ureq::Error::BodyStalled
                    | ureq::Error::Io(_)
            ),
            Self::Io(e) => matches!(
                e.kind(),
                ErrorKind::ConnectionReset
                    | ErrorKind::ConnectionAborted
                    | ErrorKind::ConnectionRefused
                    | ErrorKind::BrokenPipe
                    | ErrorKind::TimedOut
                    | ErrorKind::UnexpectedEof
                    | ErrorKind::NetworkDown
                    | ErrorKind::NetworkUnreachable
                    | ErrorKind::HostUnreachable
            ),
            Self::Api { status, told, .. } => {
                told.should_retry.unwrap_or(matches!(status, 408 | 409 | 429) || *status >= 500)
            }
            Self::Response { code, .. } => {
                matches!(code.as_deref(), Some("server_error" | "rate_limit_exceeded") | None)
            }
            Self::Decode(_) | Self::NoHomeDir | Self::Newer { .. } => false,
        }
    }

    /// How long the server asked us to wait before retrying, if it said.
    #[must_use]
    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            Self::Api { told, .. } => told.retry_after,
            _ => None,
        }
    }

    /// The failure as the user reads it once it is final: with the server's
    /// name for the request where the fault is the server's, so that it can
    /// be reported.
    #[must_use]
    pub fn report(&self) -> String {
        match self {
            Self::Api { status: status @ 500.., message, told: Told { request_id: Some(id), .. }, .. } => {
                format!("{message} (HTTP {status}, request {id})")
            }
            _ => self.to_string(),
        }
    }

    /// Whether the request was too long for the model's context window.
    /// Providers say so each in their own words (OpenAI and its kin with
    /// a code, Anthropic, Gemini, vLLM, Mistral and others in a sentence),
    /// so the message is read too; a rate limit on tokens is not this.
    #[must_use]
    pub fn is_context_overflow(&self) -> bool {
        if self.code() == Some("context_length_exceeded") {
            return true;
        }
        // A 429 is a rate limit, whatever it says.
        match self {
            Self::Api { status: 413, .. } => true,
            Self::Api { status: 400 | 422 | 500, message, .. } | Self::Response { message, .. } => {
                overflow_said(message)
            }
            _ => false,
        }
    }

    /// The model's context window, when an overflow's message names it
    /// ("maximum context length is 131072 tokens").
    #[must_use]
    pub fn context_limit(&self) -> Option<u64> {
        /// What comes just before the number, in the providers' words.
        const BEFORE: [&str; 7] = [
            "maximum context length is",
            "maximum context length of",
            "context length is",
            "context length of",
            "context window of",
            "maximum number of tokens allowed (",
            "tokens > ",
        ];
        let (Self::Api { message, .. } | Self::Response { message, .. }) = self else { return None };
        if !self.is_context_overflow() {
            return None;
        }
        let lower = message.to_ascii_lowercase();
        BEFORE.iter().find_map(|before| {
            let at = lower.find(before)? + before.len();
            let digits: String = lower[at..]
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == ',')
                .filter(char::is_ascii_digit)
                .collect();
            digits.parse::<u64>().ok().filter(|n| (1_000..=100_000_000).contains(n))
        })
    }
}

/// Whether a provider's error message says the prompt did not fit the
/// model's context.
fn overflow_said(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    let has = |words: &str| lower.contains(words);
    // A limit on tokens per minute or per day is a rate limit, not a full context.
    if has("per minute") || has("per day") || has("rate limit") || has("tpm") {
        return false;
    }
    has("context_length_exceeded")
        || has("prompt is too long")
        || has("maximum context length")
        || has("context length exceeded")
        || has("exceeds the context window")
        || has("exceeds the maximum number of tokens")
        || has("exceed context limit")
        || has("too large for model with")
        || has("input is too long")
        || has("input too long")
        || has("reduce the length of the messages")
        || (has("context") && (has("too long") || has("overflow") || has("exceed")))
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(e) => write!(f, "network error: {e}"),
            Self::Api { status, message, .. } => write!(f, "{message} (HTTP {status})"),
            Self::Response { message, .. } => f.write_str(message),
            Self::Decode(e) => write!(f, "malformed JSON: {e}"),
            // Data that is not what it should be says why in a sentence.
            Self::Io(e) if e.kind() == std::io::ErrorKind::InvalidData && e.get_ref().is_some() => write!(f, "{e}"),
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::NoHomeDir => f.write_str("could not determine the home directory"),
            Self::Newer { what } => {
                write!(f, "this {what} was saved by a newer version of AtroxaBot; update AtroxaBot to open it")
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Transport(e) => Some(e.as_ref()),
            Self::Decode(e) => Some(e),
            Self::Io(e) => Some(e),
            Self::Api { .. } | Self::Response { .. } | Self::NoHomeDir | Self::Newer { .. } => None,
        }
    }
}

impl From<ureq::Error> for Error {
    fn from(e: ureq::Error) -> Self {
        // Body read failures surface as `ureq::Error::Io`; keep them as I/O.
        match e {
            ureq::Error::Io(io) => Self::Io(io),
            other => Self::Transport(Box::new(other)),
        }
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::Decode(e)
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

#[cfg(test)]
mod tests {
    use super::{Error, Told};

    #[test]
    fn classifies_failures() {
        let response = |code: &str| Error::Response { code: Some(code.into()), message: String::new() };
        let api = |status| Error::Api { status, code: None, message: String::new(), told: Told::default() };
        assert!(response("server_error").is_retryable() && response("rate_limit_exceeded").is_retryable());
        assert!(!response("invalid_request_error").is_retryable());
        assert!(
            response("context_length_exceeded").is_context_overflow()
                && !response("context_length_exceeded").is_retryable()
        );
        assert!(
            api(503).is_retryable() && api(429).is_retryable() && !api(402).is_retryable() && !api(401).is_retryable()
        );
        let told = |status, should_retry| Error::Api {
            status,
            code: None,
            message: "Busy".into(),
            told: Told { should_retry, request_id: Some("req_1".into()), ..Told::default() },
        };
        assert!(told(408, None).is_retryable() && told(409, None).is_retryable() && !told(400, None).is_retryable());
        assert!(told(400, Some(true)).is_retryable() && !told(529, Some(false)).is_retryable(), "the server knows");
        assert_eq!(told(529, None).report(), "Busy (HTTP 529, request req_1)");
        assert_eq!(told(529, None).to_string(), "Busy (HTTP 529)");
        assert_eq!(told(401, None).report(), "Busy (HTTP 401)", "the user's to mend, not the server's");
        let said =
            |status, message: &str| Error::Api { status, code: None, message: message.into(), told: Told::default() };
        for overflow in [
            said(400, "prompt is too long: 210000 tokens > 200000 maximum"),
            said(400, "This model's maximum context length is 131,072 tokens. However, you requested 140000 tokens."),
            said(400, "The input token count (1200000) exceeds the maximum number of tokens allowed (1048576)."),
            said(
                400,
                "Prompt contains 40000 tokens and 0 draft tokens, too large for model with 32768 maximum context length",
            ),
            said(413, "Request too large"),
        ] {
            assert!(overflow.is_context_overflow() && !overflow.is_retryable(), "{overflow}");
        }
        assert_eq!(said(400, "This model's maximum context length is 131,072 tokens.").context_limit(), Some(131_072));
        assert_eq!(
            said(400, "exceeds the maximum number of tokens allowed (1048576).").context_limit(),
            Some(1_048_576)
        );
        assert_eq!(said(400, "prompt is too long: 210000 tokens > 200000 maximum").context_limit(), Some(200_000));
        assert_eq!(said(400, "prompt is too long").context_limit(), None, "no number named");
        for not in [
            said(429, "Request too large for gpt-5 on tokens per min (TPM): Limit 30000, Requested 50000."),
            said(400, "Rate limit reached: too many tokens, context exceeded per minute"),
            said(400, "Invalid tool schema"),
            said(401, "maximum context length is 8192"),
        ] {
            assert!(!not.is_context_overflow(), "{not}");
        }
        assert!(Error::Io(std::io::ErrorKind::ConnectionReset.into()).is_retryable());
        assert!(!Error::Io(std::io::Error::other("attachment missing")).is_retryable());
        assert!(Error::Transport(Box::new(ureq::Error::HostNotFound)).is_retryable(), "offline");
        assert!(!Error::Transport(Box::new(ureq::Error::Tls("bad certificate"))).is_retryable());
        assert!(!Error::Transport(Box::new(ureq::Error::BadUri("x".into()))).is_retryable());
    }
}
