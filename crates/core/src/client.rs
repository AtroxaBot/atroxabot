//! Blocking HTTP client for a model provider: Anthropic's own API, spoken
//! to with Messages (see `messages.rs`), OpenAI's own, spoken to with
//! Responses (`openai.rs`), or any other OpenAI-compatible one, spoken to
//! with Chat Completions (`completions.rs`). Which is which goes by the
//! address's host; see [`Client::wire`]. DeepSeek's own API is Chat
//! Completions with rules of its own (`deepseek.rs`).
//!
//! Every call blocks the calling thread; the desktop app runs them on worker
//! threads so the render loop never waits on the network.

use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use ureq::http::{HeaderMap, Response};

use crate::error::{Error, Result, Told};

/// Longest a response body may take to arrive, streams included.
const BODY_TIMEOUT: Duration = Duration::from_mins(30);
/// Longest wait a `Retry-After` header is trusted with.
const MAX_RETRY_AFTER: Duration = Duration::from_mins(10);
/// Anthropic's API root, whichever way its address was entered.
const ANTHROPIC: &str = "https://api.anthropic.com/v1";
/// The `anthropic-version` requests are made against.
const ANTHROPIC_VERSION: &str = "2026-10-21";
/// Most models of a provider's list that are kept.
const MAX_MODELS: usize = 5_000;
/// Most words (kinds of input, efforts) read of one listed model, and the
/// longest of them.
const MAX_WORDS: usize = 16;
/// See [`MAX_WORDS`].
const MAX_WORD: usize = 32;
/// Most bytes of a balance's answer that are read.
const MAX_BALANCE: u64 = 64 * 1024;
/// Largest answer to a web search that is read: twenty pages' summaries are
/// a twentieth of it.
const MAX_SEARCH: u64 = 1024 * 1024;
/// How long a web search may take, all told: an agent waits for it.
const SEARCH_TIMEOUT: Duration = Duration::from_secs(30);

/// A cheaply clonable handle to the API. Clones share one connection pool.
#[derive(Clone)]
pub struct Client {
    agent: ureq::Agent,
    /// The provider's API root: the part before `/chat/completions`.
    base: String,
    /// The provider's API key.
    token: Option<String>,
    /// Whether the provider is spoken to with Messages: Anthropic, or
    /// Cloudflare at its `/messages` address.
    pub(crate) anthropic: bool,
    /// Whether the provider is Cloudflare's AI REST API (AI Gateway).
    cloudflare: bool,
    /// Whether requests go to Anthropic itself, which takes its betas.
    pub(crate) first_party: bool,
    /// Whether requests go to OpenAI itself (`api.openai.com`), spoken to
    /// with its Responses API.
    pub(crate) openai: bool,
    /// Whether requests go to OpenRouter, which takes its own caching,
    /// reasoning and session fields.
    pub(crate) openrouter: bool,
    /// Whether requests go to DeepSeek itself, whose rules are `deepseek.rs`.
    pub(crate) deepseek: bool,
}

impl std::fmt::Debug for Client {
    // Hand-written so the bearer token never ends up in logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("base", &self.base)
            .field("anthropic", &self.anthropic)
            .field("openai", &self.openai)
            .field("openrouter", &self.openrouter)
            .field("deepseek", &self.deepseek)
            .field("authenticated", &self.token.is_some())
            .finish_non_exhaustive()
    }
}

/// A chat model offered by the API.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Model {
    /// Identifier sent in requests, e.g. `claude-sonnet-5.5`.
    pub id: String,
    /// Display name, e.g. `Claude Sonnet 5.5`.
    #[serde(default)]
    pub name: String,
    /// USD per million prompt tokens; `0` when the server omits it.
    #[serde(default)]
    pub input_cost_per_million: f64,
    /// USD per million generated tokens; `0` when the server omits it.
    #[serde(default)]
    pub output_cost_per_million: f64,
    /// USD per million prompt tokens read from the cache; the input price when omitted.
    #[serde(default)]
    pub cache_read_cost_per_million: Option<f64>,
    /// USD per million prompt tokens written to the cache; the input price when omitted.
    #[serde(default)]
    pub cache_write_cost_per_million: Option<f64>,
    /// Accepted input kinds, e.g. `text`, `image`, `audio`.
    #[serde(default)]
    pub input_types: Vec<String>,
    /// Prompt plus output tokens the model accepts; `0` when the server omits
    /// it. OpenRouter calls it `context_length`.
    #[serde(default, alias = "context_length")]
    pub context_window: u64,
    /// Reasoning efforts the model accepts (`none`, `minimal`, `low`,
    /// `medium`, `high`, `xhigh`, `max`); empty when it cannot reason.
    #[serde(default)]
    pub reasoning_levels: Vec<String>,
    /// The effort it reasons at unless told otherwise; empty when the server
    /// does not say. Read from the list by hand (`listed_model`): what
    /// another server puts under that name must not cost it the model.
    #[serde(skip)]
    pub default_effort: String,
    /// Most tokens one reply of it may be; `0` when the server omits it.
    /// Read by hand too.
    #[serde(skip)]
    pub max_output_tokens: u64,
}

/// What an account has left to spend, where its provider tells
/// ([`Client::balance`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Balance {
    /// Whether the account can still be answered: `false` once it is used up.
    pub available: bool,
    /// What is left, in each currency the account holds.
    pub amounts: Vec<Amount>,
}

/// What an account has left in one currency, as its provider wrote the
/// figures (`"110.00"`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Amount {
    /// The currency's code, in capitals: `USD`, `CNY`.
    pub currency: String,
    /// All that is left.
    pub total: String,
    /// The part the provider gave; empty when it does not say.
    pub granted: String,
    /// The part the user paid in; empty when it does not say.
    pub topped_up: String,
}

impl Model {
    /// Cost in USD of a response with the given token counts, pricing cached
    /// prompt tokens the way the server bills them.
    #[must_use]
    pub fn cost(&self, usage: crate::Usage) -> f64 {
        let cached = usage.cached_tokens;
        let written = usage.cache_write_tokens;
        let uncached = usage.input_tokens.saturating_sub(cached.saturating_add(written));
        (uncached as f64 * self.input_cost_per_million
            + cached as f64 * self.cache_read_cost_per_million.unwrap_or(self.input_cost_per_million)
            + written as f64 * self.cache_write_cost_per_million.unwrap_or(self.input_cost_per_million)
            + usage.output_tokens as f64 * self.output_cost_per_million)
            / 1_000_000.0
    }
}

impl Client {
    /// Creates a client for an OpenAI-compatible provider whose API root is
    /// `base_url` (e.g. `https://openrouter.ai/api/v1`), authenticated with
    /// `api_key` when there is one (local servers often need none). An
    /// address on `api.anthropic.com` means Anthropic's own API. One on
    /// `api.cloudflare.com` is AI Gateway: `…/ai/v1/messages` speaks
    /// Messages, any other of its endpoints Chat Completions at `…/ai/v1`.
    #[must_use]
    pub fn new(base_url: &str, api_key: Option<String>) -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(120)))
            // Streams may legitimately idle while a model thinks. This only bounds
            // how long a dead connection can keep the thread that reads it blocked.
            .timeout_recv_body(Some(BODY_TIMEOUT))
            .user_agent(concat!("atroxabot/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        let host = base_url.split_once("://").and_then(|(_, rest)| rest.split(['/', ':']).next());
        let on = |name: &str| host.is_some_and(|host| host.eq_ignore_ascii_case(name));
        let cloudflare = on("api.cloudflare.com");
        let base = base_url.trim_end_matches('/');
        // Whichever of Cloudflare's endpoints was pasted (`/ai/run`, `/ai/v1/chat/completions`,
        // `/ai/v1/responses`, `/ai/v1/messages`), its root is `…/ai/v1`; only `/messages` means Messages.
        let gateway = base.find("/ai/").filter(|_| cloudflare).map(|at| format!("{}/ai/v1", &base[..at]));
        let anthropic = on("api.anthropic.com") || (gateway.is_some() && base.ends_with("/messages"));
        let base = match gateway {
            _ if on("api.anthropic.com") => ANTHROPIC.to_owned(),
            Some(root) => root,
            None => base.to_owned(),
        };
        Self {
            agent,
            base,
            token: api_key,
            anthropic,
            cloudflare,
            first_party: on("api.anthropic.com"),
            openai: on("api.openai.com"),
            openrouter: on("openrouter.ai"),
            deepseek: crate::deepseek::serves(base_url),
        }
    }

    /// The same client, speaking Anthropic's Messages API whatever the
    /// address looks like: for a Claude API connection behind a proxy.
    #[must_use]
    pub fn speaking_messages(mut self) -> Self {
        self.anthropic = true;
        self
    }

    /// Lists the available chat models.
    ///
    /// # Errors
    /// Network failure or a non-success response.
    pub fn models(&self) -> Result<Vec<Model>> {
        // ponytail: Cloudflare lists no models (`GET /ai/v1/models` is a 405),
        // so their names are typed; read its list once cloudflare/ai#549 adds one.
        if self.cloudflare {
            return Ok(Vec::new());
        }
        if self.anthropic {
            let request = self.agent.get(format!("{}/models?limit=1000", self.base));
            let response = self.authorize(request.header("anthropic-version", ANTHROPIC_VERSION)).call()?;
            return Ok(crate::messages::models(&listing(response)?));
        }
        let response = self.authorize(self.agent.get(format!("{}/models", self.base))).call()?;
        let mut models: Vec<Model> = listing(response)?.iter().filter_map(listed_model).take(MAX_MODELS).collect();
        if self.deepseek {
            models.iter_mut().for_each(crate::deepseek::tune);
        }
        Ok(models)
    }

    /// Whether this provider says what the account has left
    /// ([`Client::balance`]): DeepSeek's own API does, where it is spoken
    /// to in its own way.
    #[must_use]
    pub fn tells_balance(&self) -> bool {
        self.deepseek && !self.anthropic
    }

    /// What the account has left to spend, or `None` where the provider
    /// does not tell. It costs nothing to ask.
    ///
    /// # Errors
    /// Network failure, a non-success response, or an answer that is no balance.
    pub fn balance(&self) -> Result<Option<Balance>> {
        if !self.tells_balance() {
            return Ok(None);
        }
        let address = crate::deepseek::beside(&self.base, "/user/balance");
        let mut response = check_status(self.authorize(self.agent.get(address)).call()?)?;
        let text = response.body_mut().with_config().limit(MAX_BALANCE).read_to_string()?;
        let read = crate::deepseek::balance(&serde_json::from_str(&text)?);
        read.map(Some)
            .ok_or_else(|| Error::Response { code: None, message: "The provider sent no balance.".to_owned() })
    }

    /// Whether this provider has a web search an agent's tool can ask
    /// ([`Client::search`]): DeepSeek's own API has, where it is spoken to
    /// in its own way.
    #[must_use]
    pub fn searches(&self) -> bool {
        self.deepseek && !self.anthropic
    }

    /// Searches the web with the provider's own search engine, as `body`
    /// asks (`deepseek::search_body`). Returns what the model reads of the
    /// pages found, and how many they are. The query goes where the
    /// conversation goes already, with the same key, and nowhere else.
    ///
    /// # Errors
    /// A provider without a search, network failure, a non-success response,
    /// or an answer that is no JSON.
    pub(crate) fn search(&self, body: &Value) -> Result<(String, usize)> {
        if !self.searches() {
            return Err(Error::Response { code: None, message: "This provider has no web search.".to_owned() });
        }
        let address = crate::deepseek::beside(&self.base, "/v1/tools/search");
        let request = self.agent.post(address).content_type("application/json");
        let request = self.authorize(request).config().timeout_global(Some(SEARCH_TIMEOUT)).build();
        let mut response = check_status(request.send(&serde_json::to_vec(body)?[..])?)?;
        let text = response.body_mut().with_config().limit(MAX_SEARCH).read_to_string()?;
        Ok(crate::deepseek::found(&serde_json::from_str(&text)?))
    }

    /// How many times its listed price a reply costs when it ends at `at`
    /// (Unix seconds): twice in DeepSeek's peak hours, once everywhere else.
    #[must_use]
    pub fn price_factor(&self, at: u64) -> f64 {
        if self.deepseek && crate::deepseek::peak(at) { 2.0 } else { 1.0 }
    }

    /// Whether replies from `model` use Messages: every model on Anthropic
    /// (or Cloudflare's `/messages`), and Claude (`anthropic/…`) anywhere on
    /// Cloudflare, whose Chat Completions answers Claude in Messages events.
    pub(crate) fn speaks_messages(&self, model: &str) -> bool {
        self.anthropic || (self.cloudflare && model.starts_with("anthropic/"))
    }

    /// How replies from `model` are asked for: Messages where
    /// [`Client::speaks_messages`], OpenAI's Responses on OpenAI itself,
    /// Chat Completions everywhere else.
    #[must_use]
    pub fn wire(&self, model: &str) -> crate::Wire {
        if self.speaks_messages(model) {
            crate::Wire::Messages
        } else if self.openai {
            crate::Wire::Responses
        } else {
            crate::Wire::Chat
        }
    }

    /// POSTs `body` as JSON, authenticated, and returns the raw response
    /// after checking the status. Used by streaming calls that consume the
    /// body incrementally.
    pub(crate) fn post(&self, path: &str, body: &Value) -> Result<Response<ureq::Body>> {
        let request = self.agent.post(format!("{}{path}", self.base)).content_type("application/json");
        check_status(self.authorize(request).send(&serde_json::to_vec(body)?[..])?)
    }

    /// POSTs `body` to `/messages`, with Anthropic's version and the
    /// `betas` the request opts into (only Anthropic itself takes any).
    pub(crate) fn post_messages(&self, body: &Value, betas: &str) -> Result<Response<ureq::Body>> {
        let mut request = self
            .agent
            .post(format!("{}/messages", self.base))
            .content_type("application/json")
            .header("anthropic-version", ANTHROPIC_VERSION);
        if self.first_party {
            request = request.header("anthropic-beta", betas);
        }
        check_status(self.authorize(request).send(&serde_json::to_vec(body)?[..])?)
    }

    /// `request` with the provider's credentials: Anthropic's own header,
    /// or a bearer token (Cloudflare's, with its default gateway named,
    /// which its own Workers AI models need).
    fn authorize<B>(&self, mut request: ureq::RequestBuilder<B>) -> ureq::RequestBuilder<B> {
        if self.cloudflare {
            request = request.header("cf-aig-gateway-id", "default");
        }
        match &self.token {
            Some(token) if self.anthropic && !self.cloudflare => request.header("x-api-key", token),
            Some(token) => request.header("Authorization", format!("Bearer {token}")),
            None => request,
        }
    }
}

/// A model as an OpenAI-compatible `/models` lists it; `None` for an entry
/// that is no model. What it takes in is DeepSeek's `input_modalities` or
/// OpenRouter's `architecture.input_modalities` when it does not say so
/// itself: a model that takes no pictures is never shown one. How hard it
/// reasons is DeepSeek's `effort` likewise.
fn listed_model(entry: &Value) -> Option<Model> {
    let mut model = Model::deserialize(entry).ok().filter(|model| !model.id.is_empty())?;
    let words = |path: &str| {
        let list = entry.pointer(path).and_then(Value::as_array)?;
        Some(list.iter().filter_map(Value::as_str).filter(|word| word.len() <= MAX_WORD).take(MAX_WORDS))
    };
    if model.input_types.is_empty()
        && let Some(kinds) = words("/input_modalities").or_else(|| words("/architecture/input_modalities"))
    {
        model.input_types = kinds.map(str::to_owned).collect();
    }
    if model.reasoning_levels.is_empty()
        && let Some(levels) = words("/effort/supported_levels")
    {
        model.reasoning_levels = levels.map(str::to_owned).collect();
    }
    model.max_output_tokens = entry.get("max_output_tokens").and_then(Value::as_u64).unwrap_or(0);
    if model.default_effort.is_empty()
        && let Some(level) = entry.pointer("/effort/default_level").and_then(Value::as_str)
        && model.reasoning_levels.iter().any(|known| known == level)
    {
        level.clone_into(&mut model.default_effort);
    }
    Some(model)
}

/// The entries (`data`) of a `/models` answer, after checking the status code.
fn listing(response: Response<ureq::Body>) -> Result<Vec<Value>> {
    #[derive(Deserialize)]
    struct Body {
        data: Vec<Value>,
    }
    let mut response = check_status(response)?;
    let text = response.body_mut().read_to_string()?;
    Ok(serde_json::from_str::<Body>(&text)?.data)
}

/// Turns non-2xx responses into [`Error::Api`], extracting the server's
/// message from the OpenAI-style `{"error": {...}}` envelope when present.
fn check_status(mut response: Response<ureq::Body>) -> Result<Response<ureq::Body>> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let told = told(response.headers());
    let text = response.body_mut().read_to_string().unwrap_or_default();
    let (code, message) = parse_error_body(&text);
    Err(Error::Api {
        status: status.as_u16(),
        code,
        message: message.unwrap_or_else(|| status.canonical_reason().unwrap_or("request failed").to_owned()),
        told,
    })
}

/// What the headers of a failure say of it. A wait that is nothing, or
/// nonsense, is none: the app's own waits are used then.
fn told(headers: &HeaderMap) -> Told {
    let said = |name: &str| headers.get(name).and_then(|value| value.to_str().ok()).map(str::trim);
    let number = |name: &str| said(name).and_then(|value| value.parse::<f64>().ok());
    // A date is measured against the answer's own, so a clock set wrong here does no harm.
    let until = || {
        let seconds = http_date(said("retry-after")?)?.checked_sub(http_date(said("date")?)?)?;
        Some(seconds as f64)
    };
    let seconds = number("retry-after-ms").map(|ms| ms / 1000.0).or_else(|| number("retry-after")).or_else(until);
    Told {
        retry_after: seconds
            .filter(|seconds| *seconds > 0.0)
            .map(|seconds| Duration::from_secs_f64(seconds.min(MAX_RETRY_AFTER.as_secs_f64()))),
        should_retry: match said("x-should-retry") {
            Some("true") => Some(true),
            Some("false") => Some(false),
            _ => None,
        },
        // Anthropic's name for it, or everyone else's. It is shown, so it has to look like one.
        request_id: said("request-id")
            .or_else(|| said("x-request-id"))
            .filter(|id| (1..=100).contains(&id.len()))
            .filter(|id| id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
            .map(str::to_owned),
    }
}

/// The seconds since the Unix epoch of a date as HTTP writes it
/// (`Wed, 21 Oct 2026 07:28:00 GMT`); its two obsolete forms are not read.
fn http_date(value: &str) -> Option<u64> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let parts: Vec<&str> = value.split_once(", ")?.1.split(' ').collect();
    let [day, month, year, time, "GMT"] = parts[..] else { return None };
    let month = MONTHS.iter().position(|name| *name == month)? as u64;
    let (day, year) = (day.parse::<u64>().ok()?, year.parse::<u64>().ok()?);
    let clock: Vec<u64> = time.split(':').map(str::parse).collect::<Result<_, _>>().ok()?;
    let [hours, minutes, seconds] = clock[..] else { return None };
    if !(1970..=9999).contains(&year) || !(1..=31).contains(&day) || hours > 23 || minutes > 59 || seconds > 60 {
        return None;
    }
    // Howard Hinnant's `days_from_civil`: years begin in March, so a leap day is a year's last.
    let year = if month < 2 { year - 1 } else { year };
    let day_of_year = (153 * ((month + 10) % 12) + 2) / 5 + day - 1;
    let days = year * 365 + year / 4 - year / 100 + year / 400 + day_of_year - 719_468;
    Some(days * 86_400 + hours * 3_600 + minutes * 60 + seconds)
}

/// Extracts `(code, message)` from an error body. Accepts both
/// `{"error": {"code", "message"}}` and flat `{"error": "code", "message"}`;
/// OpenRouter's code is a number, its kind in `metadata.error_type`.
pub(crate) fn parse_error_body(text: &str) -> (Option<String>, Option<String>) {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return (None, None);
    };
    let error = value.get("error").unwrap_or(&value);
    let field = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_owned);
    let code = field(error, "code")
        .or_else(|| error.pointer("/metadata/error_type").and_then(Value::as_str).map(str::to_owned))
        .or_else(|| error.as_str().map(str::to_owned));
    let message = field(error, "message").or_else(|| field(&value, "message"));
    (code, message)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{Client, Model, http_date, parse_error_body, told};
    use crate::Usage;

    /// What is sent to a provider today can be kept and read once its key exchange is broken, so the
    /// connection agrees on a key a quantum computer does not break (X25519 with ML-KEM-768) wherever
    /// the server can. Cloudflare's servers can, and say what a connection agreed on.
    #[test]
    #[ignore = "goes online: asks Cloudflare which key exchange the connection agreed on"]
    fn a_connection_agrees_on_a_post_quantum_key() {
        let client = Client::new("https://www.cloudflare.com", None);
        let mut answer = client.agent.get("https://www.cloudflare.com/cdn-cgi/trace").call().expect("answered");
        let said = answer.body_mut().read_to_string().expect("text");
        assert!(said.lines().any(|line| line == "kex=X25519MLKEM768"), "{said}");
    }

    #[test]
    fn model_pricing() {
        let json = r#"{"id":"m","name":"M","input_cost_per_million":2,"output_cost_per_million":10}"#;
        let model: Model = serde_json::from_str(json).unwrap();
        let cost = model.cost(Usage::new(1_000, 500));
        assert!((cost - 0.007).abs() < 1e-12);
        let bare: Model = serde_json::from_str(r#"{"id":"m"}"#).unwrap();
        assert!(bare.cost(Usage::new(5, 5)).abs() < f64::EPSILON);
        assert_eq!(bare.context_window, 0);

        // 1M input: 600k cached at 0.2, 100k written at 2.5, 300k plain at 2.
        let json = r#"{"id":"m","input_cost_per_million":2,"output_cost_per_million":10,
            "cache_read_cost_per_million":0.2,"cache_write_cost_per_million":2.5,"context_window":1000000}"#;
        let cached: Model = serde_json::from_str(json).unwrap();
        let usage =
            Usage { input_tokens: 1_000_000, output_tokens: 0, cached_tokens: 600_000, cache_write_tokens: 100_000 };
        assert!((cached.cost(usage) - (0.6 + 0.12 + 0.25)).abs() < 1e-9);
        assert_eq!(cached.context_window, 1_000_000);
    }

    #[test]
    fn counts_no_provider_could_mean_are_priced_without_overflow() {
        let json = r#"{"id":"m","input_cost_per_million":2,"output_cost_per_million":10}"#;
        let model: Model = serde_json::from_str(json).unwrap();
        let usage = Usage { input_tokens: 10, output_tokens: 0, cached_tokens: u64::MAX, cache_write_tokens: 5 };
        assert!(model.cost(usage).is_finite());
    }

    #[test]
    fn anthropic_is_known_by_its_host() {
        let client = |url: &str| super::Client::new(url, None);
        for url in
            ["https://api.anthropic.com", "https://API.anthropic.com/v1/messages", "http://api.anthropic.com:443/"]
        {
            assert!(client(url).anthropic && client(url).base == super::ANTHROPIC, "{url}");
        }
        for url in ["https://openrouter.ai/api/v1", "https://api.anthropic.com.evil.example/v1", "api.anthropic.com"] {
            assert!(!client(url).anthropic, "{url}");
        }
        assert_eq!(client("http://localhost:11434/v1/").base, "http://localhost:11434/v1");
        assert!(!client("https://example.com/v1/messages").anthropic, "only Cloudflare's /messages");
    }

    #[test]
    fn what_a_model_takes_in_is_read_where_openrouter_says_it() {
        let entry = serde_json::json!({ "id": "x/text-only", "context_length": 8192, "architecture": { "input_modalities": ["text"] } });
        let model = super::listed_model(&entry).unwrap();
        assert_eq!((model.input_types, model.context_window), (vec!["text".to_owned()], 8192));
        let own = serde_json::json!({ "id": "m", "input_types": ["text", "image"], "architecture": { "input_modalities": ["text"] } });
        assert_eq!(super::listed_model(&own).unwrap().input_types, ["text", "image"]);
        assert!(super::listed_model(&serde_json::json!({ "object": "list" })).is_none());
        assert!(super::listed_model(&serde_json::json!("odd")).is_none());
    }

    #[test]
    fn what_deepseek_lists_of_a_model_is_read() {
        let entry = serde_json::json!({
            "id": "deepseek-v4-pro", "object": "model", "owned_by": "deepseek", "name": "DeepSeek-V4-Pro",
            "context_window": 1_048_576, "max_output_tokens": 393_216,
            "input_modalities": ["text"], "output_modalities": ["text"],
            "effort": { "supported_levels": ["low", "high", "max"], "default_level": "high" },
            "api_capabilities": { "anthropic_messages": true },
        });
        let mut model = super::listed_model(&entry).unwrap();
        assert_eq!((model.context_window, model.max_output_tokens), (1_048_576, 393_216));
        assert_eq!(model.input_types, ["text"], "it is shown no pictures");
        assert_eq!((model.reasoning_levels.join(" "), model.default_effort.as_str()), ("low high max".into(), "high"));
        crate::deepseek::tune(&mut model);
        assert_eq!(model.reasoning_levels, ["none", "low", "high", "max"]);
        assert!(model.output_cost_per_million > 0.0);

        // Nothing it says is trusted: a default that is no level, and a list with no end.
        let odd = serde_json::json!({
            "id": "m",
            "input_modalities": (0..200).map(|at| format!("kind{at}")).collect::<Vec<_>>(),
            "effort": { "supported_levels": ["low", 7, "x".repeat(400)], "default_level": "ultra" },
        });
        let model = super::listed_model(&odd).unwrap();
        assert_eq!(model.input_types.len(), super::MAX_WORDS);
        assert_eq!((model.reasoning_levels, model.default_effort.as_str()), (vec!["low".to_owned()], ""));
        // Nor does what another server puts under these names cost it the model.
        let wrong = serde_json::json!({
            "id": "m", "effort": "high", "input_modalities": "text",
            "max_output_tokens": null, "default_effort": 7,
        });
        assert_eq!(super::listed_model(&wrong).unwrap(), Model { id: "m".into(), ..Model::default() });
    }

    #[test]
    fn the_balance_is_asked_beside_the_api_with_its_key() {
        use std::io::{BufRead as _, BufReader, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/v1", listener.local_addr().unwrap());
        // Answers one request with a balance, and tells what it was asked.
        let asked = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = Vec::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                    break;
                }
                head.push(line.trim().to_owned());
            }
            let body = r#"{"is_available":true,"balance_infos":[{"currency":"USD","total_balance":"12.34"}]}"#;
            let length = body.len();
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{body}"
            );
            head
        });
        let mut client = super::Client::new(&address, Some("sk-test".into()));
        client.deepseek = true;
        let balance = client.balance().unwrap().expect("a balance");
        assert!(balance.available);
        assert_eq!((balance.amounts[0].currency.as_str(), balance.amounts[0].total.as_str()), ("USD", "12.34"));
        let head = asked.join().unwrap();
        assert_eq!(head[0], "GET /user/balance HTTP/1.1", "beside the API's root, not under its version");
        let key = head.iter().any(|line| line.eq_ignore_ascii_case("authorization: Bearer sk-test"));
        assert!(key, "{head:?}");
    }

    #[test]
    fn a_search_is_asked_beside_the_api_with_its_key() {
        use std::io::{BufRead as _, BufReader, Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/beta", listener.local_addr().unwrap());
        // Answers one search with a page, and tells what it was asked and with which words.
        let asked = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut head, mut length) = (Vec::new(), 0);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap_or(0);
                }
                head.push(line.trim().to_owned());
            }
            let mut sent = vec![0; length];
            reader.read_exact(&mut sent).unwrap();
            let body = r#"{"results":[{"title":"Rust","url":"https://www.rust-lang.org/","summary":"A language."}]}"#;
            let length = body.len();
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{body}"
            );
            (head, serde_json::from_slice::<serde_json::Value>(&sent).unwrap())
        });
        let mut client = super::Client::new(&address, Some("sk-test".into()));
        client.deepseek = true;
        assert!(client.searches());
        let body = crate::deepseek::search_body(&serde_json::json!({ "query": "rust", "count": 3 })).unwrap();
        let (pages, count) = client.search(&body).unwrap();
        assert_eq!((pages.as_str(), count), ("1. Rust\n   https://www.rust-lang.org/\n   A language.\n", 1));
        let (head, sent) = asked.join().unwrap();
        assert_eq!(head[0], "POST /v1/tools/search HTTP/1.1", "beside the API's root, whichever version it names");
        let key = head.iter().any(|line| line.eq_ignore_ascii_case("authorization: Bearer sk-test"));
        assert!(key, "{head:?}");
        assert_eq!(sent, serde_json::json!({ "query": "rust", "count": 3, "need_content": false }));

        // Nobody else is asked: not another provider, nor DeepSeek spoken to as Anthropic's API is.
        let other = super::Client::new("http://127.0.0.1:1/v1", Some("sk-other".into()));
        let refused = other.search(&body).unwrap_err();
        let unasked =
            matches!(&refused, crate::error::Error::Response { message, .. } if message.contains("no web search"));
        assert!(!other.searches() && unasked, "refused before anything is sent: {refused}");
        assert!(!super::Client::new("https://api.deepseek.com/anthropic", None).speaking_messages().searches());
        assert!(super::Client::new("https://api.deepseek.com", None).searches());
    }

    #[test]
    fn deepseek_is_known_by_its_host() {
        let client = |url: &str| super::Client::new(url, None);
        let deepseek = client("https://api.deepseek.com/v1/");
        assert!(deepseek.deepseek && deepseek.tells_balance() && !deepseek.openai && !deepseek.anthropic);
        assert_eq!(deepseek.wire("deepseek-flash"), crate::Wire::Chat);
        // Friday 1 March 2024: 02:00 UTC is a peak hour, 12:00 is not.
        assert!((deepseek.price_factor(1_709_251_200 + 2 * 3_600) - 2.0).abs() < f64::EPSILON);
        assert!((deepseek.price_factor(1_709_251_200 + 12 * 3_600) - 1.0).abs() < f64::EPSILON);
        let other = client("https://openrouter.ai/api/v1");
        assert!(!other.deepseek && !other.tells_balance());
        // Spoken to as Anthropic's API is, its key goes in another header: the balance is not asked.
        assert!(!client("https://api.deepseek.com/anthropic").speaking_messages().tells_balance());
        assert!((other.price_factor(1_709_251_200 + 2 * 3_600) - 1.0).abs() < f64::EPSILON);
        assert_eq!(other.balance().unwrap(), None, "no request: only DeepSeek tells");
    }

    #[test]
    fn each_host_gets_its_wire() {
        use crate::Wire;
        let client = |url: &str| super::Client::new(url, None);
        assert_eq!(client("https://api.anthropic.com").wire("claude-opus-5-5"), Wire::Messages);
        assert_eq!(client("https://api.openai.com/v1").wire("gpt-5.6"), Wire::Responses);
        assert_eq!(client("https://API.openai.com/v1/").wire("o4-mini"), Wire::Responses);
        let openrouter = client("https://openrouter.ai/api/v1");
        assert!(openrouter.openrouter && !openrouter.openai);
        assert_eq!(openrouter.wire("anthropic/claude-opus-5.5"), Wire::Chat, "OpenRouter speaks Chat Completions");
        assert_eq!(client("http://localhost:11434/v1").wire("llama4"), Wire::Chat);
        assert_eq!(client("https://api.openai.com.evil.example/v1").wire("gpt-5.6"), Wire::Chat);
        assert_eq!(client("https://proxy.example/v1").speaking_messages().wire("claude-opus-5-5"), Wire::Messages);
    }

    #[test]
    fn cloudflare_speaks_what_its_address_ends_in() {
        let account = "https://api.cloudflare.com/client/v4/accounts/abc";
        let root = format!("{account}/ai/v1");
        let messages = super::Client::new(&format!("{root}/messages/"), None);
        assert!(messages.cloudflare && messages.anthropic && messages.base == root);
        for end in ["/ai/v1", "/ai/v1/chat/completions", "/ai/v1/responses", "/ai/run"] {
            let completions = super::Client::new(&format!("{account}{end}"), None);
            assert!(completions.cloudflare && !completions.anthropic && completions.base == root, "{end}");
            // Its Chat Completions answers Claude in Messages events: Claude speaks Messages.
            assert!(completions.speaks_messages("anthropic/claude-haiku-5.5"), "{end}");
            assert!(!completions.speaks_messages("@cf/google/gemma-4"), "{end}");
        }
        assert!(
            !super::Client::new("https://openrouter.ai/api/v1", None).speaks_messages("anthropic/claude-haiku-5.5")
        );
        assert!(super::Client::new(&root, None).models().unwrap().is_empty(), "no request: Cloudflare lists none");
    }

    #[test]
    fn error_bodies() {
        let nested = r#"{"error":{"message":"Wrong code","type":"x","code":"invalid_code"}}"#;
        assert_eq!(parse_error_body(nested), (Some("invalid_code".into()), Some("Wrong code".into())));
        let flat = r#"{"error":"authorization_pending","message":"Not yet"}"#;
        assert_eq!(parse_error_body(flat), (Some("authorization_pending".into()), Some("Not yet".into())));
        assert_eq!(parse_error_body("<html>"), (None, None));
        let openrouter =
            r#"{"error":{"code":400,"message":"Too long","metadata":{"error_type":"context_length_exceeded"}}}"#;
        assert_eq!(parse_error_body(openrouter), (Some("context_length_exceeded".into()), Some("Too long".into())));
    }

    #[test]
    fn what_a_failure_is_told_with() {
        let told = |headers: &[(&'static str, &str)]| {
            let pairs = headers.iter().map(|(name, value)| {
                (ureq::http::HeaderName::from_static(name), ureq::http::HeaderValue::from_str(value).unwrap())
            });
            told(&pairs.collect())
        };
        let wait = |value: &str| told(&[("retry-after", value)]).retry_after;
        assert_eq!(wait(" 7 "), Some(Duration::from_secs(7)));
        assert_eq!(wait("0.5"), Some(Duration::from_millis(500)));
        for long in ["999999", "1e300", "inf"] {
            assert_eq!(wait(long), Some(super::MAX_RETRY_AFTER), "{long} is capped");
        }
        for none in ["0", "-3", "NaN", "soon", "", "Wed, 21 Oct 2026 07:28:30 GMT"] {
            assert_eq!(wait(none), None, "{none:?}");
        }
        assert_eq!(
            told(&[("retry-after-ms", "1500"), ("retry-after", "2")]).retry_after,
            Some(Duration::from_millis(1500)),
            "the finer of the two"
        );
        let date = |now: &str| told(&[("retry-after", "Wed, 21 Oct 2026 07:28:30 GMT"), ("date", now)]).retry_after;
        assert_eq!(date("Wed, 21 Oct 2026 07:28:00 GMT"), Some(Duration::from_secs(30)));
        assert_eq!(date("Wed, 21 Oct 2026 07:29:00 GMT"), None, "gone by");

        assert_eq!(told(&[("x-should-retry", "false")]).should_retry, Some(false));
        assert_eq!(told(&[("x-should-retry", "true")]).should_retry, Some(true));
        assert_eq!(told(&[("x-should-retry", "perhaps")]).should_retry, None);

        let id = |name: &'static str, value: &str| told(&[(name, value)]).request_id;
        assert_eq!(id("request-id", "req_011CSHoEeq").as_deref(), Some("req_011CSHoEeq"));
        assert_eq!(id("x-request-id", "0f3a-11").as_deref(), Some("0f3a-11"));
        assert_eq!(id("request-id", "see [this](http://x)"), None, "only what looks like one is shown");
        assert_eq!(id("request-id", &"a".repeat(101)), None);
    }

    #[test]
    fn dates_of_http() {
        assert_eq!(http_date("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(http_date("Sun, 06 Nov 1994 08:49:37 GMT"), Some(784_111_777));
        assert_eq!(http_date("Thu, 29 Feb 2024 23:59:59 GMT"), Some(1_709_251_199));
        assert_eq!(http_date("Fri, 01 Mar 2024 00:00:00 GMT"), Some(1_709_251_200));
        for not in ["", "Sunday, 06-Nov-94 08:49:37 GMT", "Sun, 06 Nov 1994 08:49 GMT", "Sun, 06 Nov 0 08:49:37 GMT"] {
            assert_eq!(http_date(not), None, "{not:?}");
        }
        assert_eq!(http_date("Sun, 99999999999999999999 Nov 1994 08:49:37 GMT"), None);
    }
}
