//! Usage statistics: what was used, by day, provider, model, agent and
//! tool. Every response of a model is a [`Record`], logged as it ends to a
//! file of its own (`usage.jsonl`, a line each), so what a session used
//! stays counted after the session is deleted. A [`Ledger`] is that file
//! read back, summarised for whatever period the user looks at. The
//! accounts' plan limits, as last reported, are kept beside it.
//!
//! What is counted is every request made for a response ([`Reply::used`]):
//! an account's reply is a whole turn, whose every step reads the
//! conversation again and whose subagents make requests of their own. Where
//! the engine counts those by model, each model has a record of the turn.
//!
//! Days are UTC days since the Unix epoch.
// ponytail: UTC days, not the user's; a reply late in the evening west of
// Greenwich lands on the next day. Use the local offset once std has one.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{Config, write_private};
use crate::engine::Limits;
use crate::error::Result;
use crate::session::{Block, Entry, Reply, Sender, Session, Spent};

/// Seconds in a day.
const DAY: u64 = 86_400;

/// The file every response is logged to, in the data folder.
const LOG_FILE: &str = "usage.jsonl";
/// The file the accounts' plan limits are kept in.
const LIMITS_FILE: &str = "limits.json";
/// Most lines of the log that are read: far more than years of use write.
const MOST_RECORDS: usize = 2_000_000;

/// One response of a model, as the statistics see it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    /// The day it was written.
    pub day: u64,
    /// The agent's id.
    pub agent: String,
    /// The session's id.
    pub session: String,
    /// The provider it came through (a connection's id); empty when not recorded.
    pub provider: String,
    /// What that provider was called then, for when it no longer exists.
    pub provider_name: String,
    /// What its mark was known by then (`claude`, `codex`, `antigravity`, `grok`, `anthropic`, or an API's
    /// host name, as the app files its marks), for when it no longer exists; empty in records written
    /// before this was kept.
    pub provider_mark: String,
    /// The model that wrote it.
    pub model: String,
    /// Prompt tokens, including those read from or written to the cache.
    pub input: u64,
    /// Generated tokens.
    pub output: u64,
    /// Prompt tokens read from the cache.
    pub cached: u64,
    /// Prompt tokens written to the cache.
    pub written: u64,
    /// Its cost in USD, when known.
    pub cost: f64,
    /// The user messages it answered (the first reply of a turn carries them).
    pub prompts: u64,
    /// The tools it called, and whether each failed.
    pub tools: Vec<(String, bool)>,
    /// Whether this is only what another model used for a response (a subagent's requests, say): the
    /// response has a record of its own, and this one is none to count.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub part: bool,
}

/// Sums over some records.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Tally {
    /// Prompt tokens, cached ones included.
    pub input: u64,
    /// Generated tokens.
    pub output: u64,
    /// Prompt tokens read from the cache.
    pub cached: u64,
    /// Prompt tokens written to the cache.
    pub written: u64,
    /// Cost in USD.
    pub cost: f64,
    /// Model responses.
    pub replies: u64,
    /// User messages.
    pub prompts: u64,
    /// Tool calls.
    pub tools: u64,
}

impl Tally {
    fn add(&mut self, record: &Record) {
        self.input += record.input;
        self.output += record.output;
        self.cached += record.cached;
        self.written += record.written;
        self.cost += record.cost;
        self.replies += u64::from(!record.part);
        self.prompts += record.prompts;
        self.tools += record.tools.len() as u64;
    }

    /// What the replies of `session` used so far: the total of [`Ledger::collect`]'s records of it,
    /// summed without making them, for what shows it while the session works.
    #[must_use]
    pub fn of(session: &Session) -> Self {
        fn calls(blocks: &[Block]) -> u64 {
            let within = |block: &Block| if let Block::Tool(call) = block { 1 + calls(&call.sub) } else { 0 };
            blocks.iter().map(within).sum()
        }
        let (mut tally, mut prompts) = (Self::default(), 0);
        for entry in session.own() {
            match entry {
                Entry::User { by: Sender::User, .. } => prompts += 1,
                Entry::User { .. } | Entry::Summary { .. } | Entry::Note { .. } => {}
                Entry::Reply(reply) => {
                    let used = reply.used();
                    tally.input += used.input_tokens;
                    tally.output += used.output_tokens;
                    tally.cached += used.cached_tokens;
                    tally.written += used.cache_write_tokens;
                    tally.cost += reply.cost;
                    tally.replies += 1;
                    tally.prompts += std::mem::take(&mut prompts);
                    tally.tools += calls(&reply.blocks);
                }
            }
        }
        tally
    }

    /// Tokens in and out.
    #[must_use]
    pub fn tokens(&self) -> u64 {
        self.input + self.output
    }

    /// The share of prompt tokens that came from the cache, `0..=1`.
    #[must_use]
    pub fn cache_rate(&self) -> f64 {
        if self.input == 0 { 0.0 } else { self.cached as f64 / self.input as f64 }
    }
}

/// A tool and how it fared.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolStat {
    /// Its name.
    pub name: String,
    /// Times it was called.
    pub calls: u64,
    /// Calls that failed or were refused.
    pub errors: u64,
}

/// The tool calls of a session, by tool: what [`Tally::tools`] counts, told apart.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Calls {
    /// Each tool called, the most calls first.
    pub tools: Vec<ToolStat>,
    /// How many of the calls were a subagent's.
    pub delegated: u64,
}

impl Calls {
    /// The calls of `session`, those of its subagents included.
    #[must_use]
    pub fn of(session: &Session) -> Self {
        fn count<'a>(blocks: &'a [Block], inner: bool, tools: &mut BTreeMap<&'a str, ToolStat>, delegated: &mut u64) {
            for block in blocks {
                let Block::Tool(call) = block else { continue };
                let tool = tools.entry(&call.name).or_default();
                tool.calls += 1;
                tool.errors += u64::from(call.is_error);
                *delegated += u64::from(inner);
                count(&call.sub, true, tools, delegated);
            }
        }
        let (mut tools, mut delegated) = (BTreeMap::new(), 0);
        for entry in session.own() {
            if let Entry::Reply(reply) = entry {
                count(&reply.blocks, false, &mut tools, &mut delegated);
            }
        }
        let mut tools: Vec<ToolStat> =
            tools.into_iter().map(|(name, tool)| ToolStat { name: name.to_owned(), ..tool }).collect();
        // The most called first; among equals, by name, as the map had them.
        tools.sort_by_key(|tool| std::cmp::Reverse(tool.calls));
        Self { tools, delegated }
    }

    /// How many calls there were.
    #[must_use]
    pub fn total(&self) -> u64 {
        self.tools.iter().map(|tool| tool.calls).sum()
    }

    /// How many of them failed or were refused.
    #[must_use]
    pub fn failed(&self) -> u64 {
        self.tools.iter().map(|tool| tool.errors).sum()
    }
}

/// What a provider used in a period.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProviderUse {
    /// The connection's id; empty for what was not recorded with one.
    pub id: String,
    /// What it was last called.
    pub name: String,
    /// What its mark is known by ([`Record::provider_mark`]): as last recorded, or else as the models it
    /// answered with and the tools they called tell ([`mark_of`]); empty when neither says.
    pub mark: String,
    /// What it used.
    pub tally: Tally,
}

/// The platform a model is of, by its name: `claude`, `openai`, `gemini` or `grok`.
fn family(model: &str) -> Option<&'static str> {
    let model = model.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| model.contains(word));
    let reasoning = model.len() > 1 && model.starts_with('o') && model.as_bytes()[1].is_ascii_digit();
    if has(&["claude", "opus", "sonnet", "haiku", "fable", "mythos"]) {
        Some("claude")
    } else if has(&["gpt", "codex"]) || reasoning {
        Some("openai")
    } else if has(&["gemini"]) {
        Some("gemini")
    } else if has(&["grok"]) {
        Some("grok")
    } else {
        None
    }
}

/// The mark of a provider whose records did not keep one, as what it answered with tells: the platform
/// of its models (`families`, `None` where they disagree), and whether the app's own tools were called
/// through it (`own_tools`), which makes it an API rather than an account. An account's mark where the
/// models alone say it: what the app adds most is accounts.
fn mark_of(families: Option<&str>, own_tools: bool) -> &'static str {
    match (families, own_tools) {
        (Some("claude"), false) => "claude",
        (Some("claude"), true) => "anthropic",
        (Some("openai"), false) => "codex",
        (Some("openai"), true) => "openai",
        (Some("gemini"), false) => "antigravity",
        (Some("gemini"), true) => "gemini",
        (Some("grok"), _) => "grok",
        _ => "",
    }
}

/// The tools the app runs itself for an API provider's agent (`tools::run`, and its subagents): an
/// account's agent calls its own.
const OWN_TOOLS: [&str; 9] = ["read", "write", "edit", "list", "search", "shell", "job", "fetch", "agent"];

/// The statistics of a period.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Summary {
    /// Everything in it.
    pub total: Tally,
    /// By provider, the most tokens first.
    pub providers: Vec<ProviderUse>,
    /// By model, the most tokens first.
    pub models: Vec<(String, Tally)>,
    /// By agent id, the most tokens first.
    pub agents: Vec<(String, Tally)>,
    /// By tool, the most calls first.
    pub tools: Vec<ToolStat>,
    /// Sessions something happened in.
    pub sessions: usize,
    /// Days something happened on.
    pub active_days: usize,
    /// The day with the most tokens, and how many.
    pub busiest: Option<(u64, u64)>,
}

/// Every response of every session.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ledger {
    /// The responses, in no particular order.
    pub records: Vec<Record>,
}

impl Ledger {
    /// Reads the responses out of `sessions`. A reply saved before replies
    /// were dated counts on the day its session was last changed.
    #[must_use]
    pub fn collect(sessions: &[Session]) -> Self {
        let mut records = Vec::new();
        for session in sessions {
            // What a fork took from the session it came from was used there, and is counted there.
            let mut prompts = 0;
            for entry in session.own() {
                match entry {
                    Entry::User { by: Sender::User, .. } => prompts += 1,
                    Entry::User { .. } | Entry::Summary { .. } | Entry::Note { .. } => {}
                    Entry::Reply(reply) => records.extend(records_of(session, reply, std::mem::take(&mut prompts))),
                }
            }
        }
        Self { records }
    }

    /// The records of the latest response of `session`, as [`Ledger::collect`] makes them, without
    /// making those of the responses before it: what is logged as each one ends. None without one.
    #[must_use]
    pub fn latest(session: &Session) -> Vec<Record> {
        let is_reply = |entry: &Entry| matches!(entry, Entry::Reply(_));
        let Some(at) = session.entries.iter().rposition(is_reply) else { return Vec::new() };
        let Some(Entry::Reply(reply)) = session.entries.get(at) else { return Vec::new() };
        // The user messages since the response before it are the ones it answered.
        let since = session.entries[..at].iter().rposition(is_reply).map_or(0, |before| before + 1);
        let theirs = |entry: &&Entry| matches!(entry, Entry::User { by: Sender::User, .. });
        let prompts = session.entries[since..at].iter().filter(theirs).count();
        records_of(session, reply, prompts as u64)
    }

    /// Where responses are logged: `usage.jsonl` in the data folder.
    ///
    /// # Errors
    /// [`crate::Error::NoHomeDir`] if the platform reports no home directory.
    pub fn path() -> Result<PathBuf> {
        Ok(Config::dir()?.join(LOG_FILE))
    }

    /// Reads the log at `path`: a record a line, lines that are not one
    /// skipped. `None` when there is no log yet.
    #[must_use]
    pub fn read(path: &Path) -> Option<Self> {
        let text = match fs::read(path) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) if e.kind() == ErrorKind::NotFound => return None,
            // A log that cannot be read is no reason to count everything twice.
            Err(_) => return Some(Self::default()),
        };
        let records = text.lines().take(MOST_RECORDS).filter_map(|line| serde_json::from_str(line).ok()).collect();
        Some(Self { records })
    }

    /// Writes the whole log to `path`, replacing what is there.
    ///
    /// # Errors
    /// Any I/O failure.
    pub fn write(&self, path: &Path) -> Result<()> {
        let mut text = Vec::new();
        for record in &self.records {
            serde_json::to_writer(&mut text, record)?;
            text.push(b'\n');
        }
        write_private(path, &text)
    }

    /// Adds `record` to the log at `path`, as a line at its end.
    ///
    /// # Errors
    /// Any I/O failure.
    pub fn append(path: &Path, record: &Record) -> Result<()> {
        let mut line = serde_json::to_vec(record)?;
        line.push(b'\n');
        let mut options = fs::OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        // One write, so a line is never half there beside another's.
        Ok(options.open(path)?.write_all(&line)?)
    }

    /// What each day used, days without anything left out.
    #[must_use]
    pub fn days(&self) -> BTreeMap<u64, Tally> {
        let mut days: BTreeMap<u64, Tally> = BTreeMap::new();
        for record in &self.records {
            days.entry(record.day).or_default().add(record);
        }
        days
    }

    /// The statistics of the days from `from` on.
    #[must_use]
    pub fn summary(&self, from: u64) -> Summary {
        let mut summary = Summary::default();
        let (mut models, mut agents) = (BTreeMap::<&str, Tally>::new(), BTreeMap::<&str, Tally>::new());
        // By provider: its name and mark as last recorded, the platform its models agree on (`None`
        // once they do not), whether the app's own tools were called, and what it used.
        let mut providers = BTreeMap::<&str, (&str, &str, Option<Option<&'static str>>, bool, Tally)>::new();
        let mut tools = BTreeMap::<&str, ToolStat>::new();
        let (mut sessions, mut days) = (HashSet::new(), BTreeMap::<u64, u64>::new());
        for record in self.records.iter().filter(|record| record.day >= from) {
            summary.total.add(record);
            let provider = providers.entry(&record.provider).or_default();
            if !record.provider_name.is_empty() {
                provider.0 = &record.provider_name;
            }
            if !record.provider_mark.is_empty() {
                provider.1 = &record.provider_mark;
            }
            if let Some(family) = family(&record.model) {
                provider.2 = match provider.2 {
                    None => Some(Some(family)),
                    Some(Some(known)) if known == family => Some(Some(family)),
                    Some(_) => Some(None),
                };
            }
            provider.3 |= record.tools.iter().any(|(name, _)| OWN_TOOLS.contains(&name.as_str()));
            provider.4.add(record);
            models.entry(&record.model).or_default().add(record);
            agents.entry(&record.agent).or_default().add(record);
            for (name, failed) in &record.tools {
                let tool = tools.entry(name).or_default();
                tool.calls += 1;
                tool.errors += u64::from(*failed);
            }
            sessions.insert(&record.session);
            *days.entry(record.day).or_default() += record.input + record.output;
        }
        let ranked = |groups: BTreeMap<&str, Tally>| {
            let mut groups: Vec<(String, Tally)> =
                groups.into_iter().map(|(key, tally)| (key.to_owned(), tally)).collect();
            groups.sort_by_key(|(_, tally)| std::cmp::Reverse(tally.tokens()));
            groups
        };
        summary.providers = providers
            .into_iter()
            .map(|(id, (name, mark, families, own_tools, tally))| ProviderUse {
                id: id.to_owned(),
                name: name.to_owned(),
                mark: if mark.is_empty() { mark_of(families.flatten(), own_tools) } else { mark }.to_owned(),
                tally,
            })
            .collect();
        summary.providers.sort_by_key(|provider| std::cmp::Reverse(provider.tally.tokens()));
        summary.models = ranked(models);
        summary.agents = ranked(agents);
        summary.tools = tools.into_iter().map(|(name, tool)| ToolStat { name: name.to_owned(), ..tool }).collect();
        summary.tools.sort_by_key(|tool| std::cmp::Reverse(tool.calls));
        summary.sessions = sessions.len();
        summary.active_days = days.len();
        summary.busiest = days.into_iter().max_by_key(|(_, tokens)| *tokens);
        summary
    }

    /// How many days in a row something happened, up to `today` (or
    /// yesterday, if today is still quiet), and the longest such run ever.
    #[must_use]
    pub fn streaks(&self, today: u64) -> (u64, u64) {
        let days: Vec<u64> = self.days().into_keys().collect();
        let (mut longest, mut run, mut previous) = (0, 0, None);
        for day in &days {
            run = if previous.is_some_and(|previous| previous + 1 == *day) { run + 1 } else { 1 };
            longest = longest.max(run);
            previous = Some(*day);
        }
        let current = match previous {
            Some(last) if last == today || last + 1 == today => run,
            _ => 0,
        };
        (current, longest)
    }
}

/// The accounts' plan limits as they were last reported, by connection id.
/// Nothing when none were kept, or the file cannot be read.
#[must_use]
pub fn load_limits() -> HashMap<String, Limits> {
    let read = || serde_json::from_slice(&fs::read(Config::dir().ok()?.join(LIMITS_FILE)).ok()?).ok();
    read().unwrap_or_default()
}

/// Keeps the accounts' plan limits for the next start.
///
/// # Errors
/// No home directory, or any I/O failure.
pub fn save_limits<S: std::hash::BuildHasher>(limits: &HashMap<String, Limits, S>) -> Result<()> {
    write_private(&Config::dir()?.join(LIMITS_FILE), &serde_json::to_vec(limits)?)
}

/// The records of the response `reply` of `session`, which answered `prompts` user messages: one,
/// or, where the requests of its turn were counted by model ([`Reply::spent`]), one for each model.
/// The first is the response, by the model that wrote it; the others are only what another model
/// used for it ([`Record::part`]).
fn records_of(session: &Session, reply: &Reply, prompts: u64) -> Vec<Record> {
    let at = if reply.at == 0 { session.updated } else { reply.at };
    let mut tools = Vec::new();
    called(&reply.blocks, &mut tools);
    let whole = Record {
        day: at / DAY,
        agent: session.agent.clone(),
        session: session.id.clone(),
        // Only an account is on record in a session.
        provider: session.account.clone(),
        provider_name: String::new(),
        provider_mark: String::new(),
        model: if reply.model.is_empty() { "unknown".to_owned() } else { reply.model.clone() },
        input: reply.usage.input_tokens,
        output: reply.usage.output_tokens,
        cached: reply.usage.cached_tokens,
        written: reply.usage.cache_write_tokens,
        cost: reply.cost,
        prompts,
        tools,
        part: false,
    };
    // The model that wrote the reply answers for it; where it is not among those counted, the first does.
    let writer = reply.spent.iter().position(|spent| spent.model == reply.model).unwrap_or(0);
    let Some(wrote) = reply.spent.get(writer) else { return vec![whole] };
    // An engine that prices nothing leaves the reply's own cost where it was.
    let priced = reply.spent.iter().any(|spent| spent.cost > 0.0);
    let share = |spent: &Spent, of: Record| Record {
        model: if spent.model.is_empty() { of.model.clone() } else { spent.model.clone() },
        input: spent.usage.input_tokens,
        output: spent.usage.output_tokens,
        cached: spent.usage.cached_tokens,
        written: spent.usage.cache_write_tokens,
        cost: if priced { spent.cost } else { of.cost },
        ..of
    };
    let part = Record { cost: 0.0, prompts: 0, tools: Vec::new(), part: true, ..whole.clone() };
    let others = reply.spent.iter().enumerate().filter(|(at, _)| *at != writer);
    let mut records = vec![share(wrote, whole)];
    records.extend(others.map(|(_, spent)| share(spent, part.clone())));
    records
}

/// The tools called in `blocks` and whether each failed, those of subagents included.
fn called(blocks: &[Block], out: &mut Vec<(String, bool)>) {
    for block in blocks {
        if let Block::Tool(call) = block {
            out.push((call.name.clone(), call.is_error));
            called(&call.sub, out);
        }
    }
}

/// The day (since the Unix epoch) of a time in seconds.
#[must_use]
pub fn day_of(seconds: u64) -> u64 {
    seconds / DAY
}

/// The calendar date of a day since the Unix epoch: year, month (1 to 12)
/// and day of the month.
#[must_use]
pub fn civil(day: u64) -> (u64, u32, u32) {
    // Howard Hinnant's `civil_from_days`, for days on or after the epoch.
    let z = day + 719_468;
    let era = z / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day_of_month = (day_of_year - (153 * shifted_month + 2) / 5 + 1) as u32;
    let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 } as u32;
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    (year, month, day_of_month)
}

/// The weekday of a day since the Unix epoch: 0 for Sunday to 6 for Saturday.
#[must_use]
pub fn weekday(day: u64) -> u32 {
    // The epoch was a Thursday.
    ((day + 4) % 7) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::responses::Usage;
    use crate::session::{Reply, ToolUse};

    fn reply(at: u64, model: &str, usage: Usage, cost: f64, tools: &[(&str, bool)]) -> Entry {
        let blocks = tools
            .iter()
            .map(|(name, failed)| {
                Block::Tool(ToolUse { name: (*name).into(), is_error: *failed, ..ToolUse::default() })
            })
            .collect();
        Entry::from(Reply { blocks, model: model.into(), usage, cost, at, ..Reply::default() })
    }

    fn usage(input: u64, output: u64, cached: u64) -> Usage {
        Usage { input_tokens: input, output_tokens: output, cached_tokens: cached, cache_write_tokens: 0 }
    }

    fn user() -> Entry {
        Entry::User { text: "hi".into(), note: String::new(), files: Vec::new(), by: Sender::default() }
    }

    #[test]
    fn a_session_s_calls_are_told_apart_by_tool() {
        let mut session = Session::new("a");
        let inner = |name: &str| Block::Tool(ToolUse { name: name.into(), ..ToolUse::default() });
        let agent = ToolUse { name: "Agent".into(), sub: vec![inner("Read"), inner("Grep")], ..ToolUse::default() };
        session.entries = vec![
            user(),
            reply(0, "m", Usage::default(), 0.0, &[("Read", false), ("Bash", true), ("Read", false)]),
            Entry::from(Reply { blocks: vec![Block::Tool(agent)], ..Reply::default() }),
        ];
        let calls = Calls::of(&session);
        let seen: Vec<_> = calls.tools.iter().map(|tool| (tool.name.as_str(), tool.calls, tool.errors)).collect();
        assert_eq!(seen, [("Read", 3, 0), ("Agent", 1, 0), ("Bash", 1, 1), ("Grep", 1, 0)]);
        assert_eq!((calls.total(), calls.failed(), calls.delegated), (6, 1, 2));
        assert_eq!(calls.total(), Tally::of(&session).tools, "the same calls the session's total counts");
        assert_eq!(Calls::of(&Session::new("a")), Calls::default());
    }

    #[test]
    fn what_a_fork_took_from_its_session_is_counted_once() {
        let mut source = Session::new("scout");
        source.entries = vec![
            user(),
            reply(10 * DAY, "opus", usage(100, 10, 0), 0.5, &[("Read", false)]),
            user(),
            reply(10 * DAY + 1, "opus", usage(200, 20, 0), 0.25, &[]),
        ];
        let mut fork = source.fork_at(usize::MAX, true);
        assert_eq!(fork.copied, 2);
        assert_eq!(Tally::of(&fork), Tally::default(), "nothing of its own yet");
        assert_eq!(Calls::of(&fork), Calls::default());
        fork.entries.extend([user(), reply(11 * DAY, "opus", usage(50, 5, 0), 0.125, &[("Bash", false)])]);
        let own = Ledger::collect(std::slice::from_ref(&fork));
        assert_eq!(own.records.len(), 1, "only what was said in the fork is the fork's");
        // What the side panel shows of the fork, and what that opens into, come to the same.
        assert_eq!(Tally::of(&fork), own.summary(0).total);
        assert_eq!((Calls::of(&fork).total(), Tally::of(&fork).tools), (1, 1));
        // A fork of that fork took all three replies; one that lost count of them counts nothing.
        assert_eq!(fork.fork_at(usize::MAX, true).own().len(), 1, "the line that says where it came from");
        let lost = Session { copied: 9, ..fork.clone() };
        assert!(lost.own().is_empty() && Ledger::collect(&[lost]).records.is_empty());
        assert_eq!((own.records[0].prompts, own.records[0].cost), (1, 0.125));
        let both = Ledger::collect(&[source, fork]).summary(0).total;
        assert_eq!((both.replies, both.prompts, both.tools), (3, 3, 2));
        assert!((both.cost - 0.875).abs() < 1e-9);
    }

    #[test]
    fn sessions_are_tallied_by_day_model_agent_and_tool() {
        let mut a = Session::new("scout");
        a.entries = vec![
            user(),
            reply(10 * DAY + 5, "opus", usage(100, 10, 80), 0.5, &[("Read", false), ("Bash", true)]),
            reply(10 * DAY + 9, "opus", usage(200, 20, 150), 0.25, &[("Read", false)]),
            user(),
            reply(11 * DAY, "sonnet", usage(50, 5, 0), 0.0, &[]),
        ];
        let mut b = Session::new("press");
        b.updated = 13 * DAY + 1;
        // Saved before replies were dated: counted on the session's last day.
        b.entries = vec![user(), reply(0, "", usage(1_000, 100, 0), 1.0, &[])];
        // Summed without the records, a session comes to the same.
        for session in [&a, &b] {
            assert_eq!(Tally::of(session), Ledger::collect(std::slice::from_ref(session)).summary(0).total);
            let last = Ledger::collect(std::slice::from_ref(session)).records.pop();
            assert_eq!(Ledger::latest(session), last.into_iter().collect::<Vec<_>>());
        }
        assert!(Ledger::latest(&Session::new("nobody")).is_empty());
        let ledger = Ledger::collect(&[a, b]);
        assert_eq!(ledger.records.len(), 4);
        assert_eq!(ledger.records.iter().map(|r| r.prompts).collect::<Vec<_>>(), [1, 0, 1, 1]);

        let all = ledger.summary(0);
        assert_eq!((all.total.input, all.total.output, all.total.replies, all.total.prompts), (1_350, 135, 4, 3));
        assert_eq!((all.total.tools, all.sessions, all.active_days), (3, 2, 3));
        assert!((all.total.cost - 1.75).abs() < 1e-9);
        assert_eq!(all.models.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["unknown", "opus", "sonnet"]);
        assert_eq!(all.agents[0].0, "press");
        assert_eq!(all.tools[0], ToolStat { name: "Read".into(), calls: 2, errors: 0 });
        assert_eq!(all.tools[1], ToolStat { name: "Bash".into(), calls: 1, errors: 1 });
        assert_eq!(all.busiest, Some((13, 1_100)));
        assert!((all.models[1].1.cache_rate() - 230.0 / 300.0).abs() < 1e-9);

        // A period only counts its own days.
        let late = ledger.summary(11);
        assert_eq!((late.total.replies, late.sessions, late.models.len()), (2, 2, 2));
        assert_eq!(ledger.days().keys().copied().collect::<Vec<_>>(), [10, 11, 13]);
        // Two days in a row, then a gap: the run that counts ended on day 13.
        assert_eq!(ledger.streaks(13), (1, 2));
        assert_eq!(ledger.streaks(14), (1, 2), "yesterday still counts while today is quiet");
        assert_eq!(ledger.streaks(16), (0, 2));
        assert_eq!(Ledger::default().streaks(5), (0, 0));
    }

    #[test]
    fn a_turn_counts_every_request_made_for_it() {
        // A turn of an account: twenty steps on a conversation of 400,000 tokens, and a subagent of
        // another model. The reply itself says how full the context is; the turn used far more.
        let spent = vec![
            Spent { model: "haiku".into(), usage: usage(90_000, 500, 60_000), cost: 0.25 },
            Spent { model: "opus".into(), usage: usage(8_000_000, 4_000, 7_900_000), cost: 2.5 },
        ];
        let turn = Reply {
            blocks: vec![Block::Tool(ToolUse { name: "Agent".into(), ..ToolUse::default() })],
            model: "opus".into(),
            usage: usage(400_000, 200, 399_000),
            spent,
            cost: 2.75,
            at: 10 * DAY,
            ..Reply::default()
        };
        assert_eq!(turn.used(), usage(8_090_000, 4_500, 7_960_000));
        let mut session = Session::new("scout");
        session.entries = vec![user(), Entry::from(turn), user(), reply(10 * DAY, "opus", usage(100, 10, 0), 0.5, &[])];
        // How full the context is stays what the latest reply says of itself.
        assert_eq!((session.context_tokens(), session.tokens()), (110, 8_094_610));

        let ledger = Ledger::collect(std::slice::from_ref(&session));
        let rows = ledger.records.iter().map(|r| (r.model.as_str(), r.input, r.prompts, r.tools.len(), r.part));
        let rows: Vec<_> = rows.collect();
        // The model that wrote the reply first, with what it answered and called; the other's share after.
        assert_eq!(rows, [("opus", 8_000_000, 1, 1, false), ("haiku", 90_000, 0, 0, true), ("opus", 100, 1, 0, false)]);
        let all = ledger.summary(0);
        assert_eq!(Tally::of(&session), all.total);
        assert_eq!((all.total.input, all.total.output, all.total.cached), (8_090_100, 4_510, 7_960_000));
        assert_eq!((all.total.replies, all.total.prompts, all.total.tools), (2, 2, 1), "a share is no response");
        assert!((all.total.cost - 3.25).abs() < 1e-9);
        let models: Vec<_> = all.models.iter().map(|(name, tally)| (name.as_str(), tally.input, tally.cost)).collect();
        assert_eq!(models, [("opus", 8_000_100, 3.0), ("haiku", 90_000, 0.25)]);
        // What is logged as the turn ends is both of its records; a share is marked in the log.
        session.entries.truncate(2);
        assert_eq!(Ledger::latest(&session), ledger.records[..2]);
        let line = serde_json::to_string(&ledger.records[1]).unwrap();
        assert!(
            line.contains(r#""part":true"#) && !serde_json::to_string(&ledger.records[0]).unwrap().contains("part")
        );

        // An engine that prices nothing (Codex, Antigravity) counts its turn under the reply's model.
        let unpriced = Reply {
            model: "gpt".into(),
            usage: usage(1_200, 40, 1_000),
            spent: vec![Spent { model: "gpt".into(), usage: usage(2_200, 90, 1_000), cost: 0.0 }],
            at: DAY,
            ..Reply::default()
        };
        session.entries = vec![user(), Entry::from(unpriced)];
        let record = Ledger::latest(&session).pop().expect("a record");
        assert_eq!((record.input, record.output, record.cost, record.part), (2_200, 90, 0.0, false));
    }

    #[test]
    fn the_log_outlives_the_sessions() {
        let dir = std::env::temp_dir().join(format!("atroxabot-usage-{}", crate::new_id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("usage.jsonl");
        assert!(Ledger::read(&path).is_none(), "no log yet");
        let record = |provider: &str, name: &str, input: u64| Record {
            day: 10,
            provider: provider.into(),
            provider_name: name.into(),
            model: "opus".into(),
            input,
            tools: vec![("Read".into(), false)],
            ..Record::default()
        };
        Ledger { records: vec![record("work", "Work", 100)] }.write(&path).expect("write");
        Ledger::append(&path, &record("work", "Office", 50)).expect("append");
        Ledger::append(&path, &record("", "", 7)).expect("append");
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .and_then(|mut f| f.write_all(b"not a record\n{\"day\":\n"))
            .expect("junk");
        let ledger = Ledger::read(&path).expect("a log");
        assert_eq!(ledger.records.len(), 3, "lines that are no records are skipped");
        let summary = ledger.summary(0);
        // A provider is known by its id, under the name it was last given.
        let providers: Vec<(&str, &str, u64)> =
            summary.providers.iter().map(|p| (p.id.as_str(), p.name.as_str(), p.tally.input)).collect();
        assert_eq!(providers, [("work", "Office", 150), ("", "", 7)]);
        assert_eq!(summary.total.tools, 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_provider_keeps_its_mark_after_it_is_gone() {
        let record = |provider: &str, mark: &str, model: &str, tool: &str| Record {
            provider: provider.into(),
            provider_mark: mark.into(),
            model: model.into(),
            input: 10,
            tools: if tool.is_empty() { Vec::new() } else { vec![(tool.into(), false)] },
            ..Record::default()
        };
        let ledger = Ledger {
            records: vec![
                // As it was recorded: the latest mark.
                record("kept", "", "claude-opus-5-5", ""),
                record("kept", "openrouter", "claude-opus-5-5", ""),
                // Recorded before marks were kept: its models and tools say it.
                record("account", "", "claude-opus-4-8", "Bash"),
                record("account", "", "claude-sonnet-5", ""),
                record("account", "", "unknown", ""),
                record("api", "", "claude-haiku-4-5", "read"),
                record("codex", "", "gpt-5.5-codex", "shell"),
                record("codex-account", "", "o4-mini", ""),
                record("antigravity", "", "gemini-3-pro", ""),
                record("grok", "", "grok-4", ""),
                // Models of two platforms, or of none known: no mark is guessed.
                record("mixed", "", "claude-opus-5-5", ""),
                record("mixed", "", "gpt-5", ""),
                record("local", "", "llama3.3", ""),
            ],
        };
        let marks: HashMap<String, String> =
            ledger.summary(0).providers.into_iter().map(|provider| (provider.id, provider.mark)).collect();
        let mark = |id: &str| marks[id].as_str();
        assert_eq!(mark("kept"), "openrouter");
        assert_eq!(mark("account"), "claude");
        assert_eq!(mark("api"), "anthropic");
        assert_eq!(mark("codex"), "openai", "the same mark as Codex's");
        assert_eq!(mark("codex-account"), "codex");
        assert_eq!(mark("antigravity"), "antigravity");
        assert_eq!(mark("grok"), "grok");
        assert_eq!((mark("mixed"), mark("local")), ("", ""));
        // An old line has no mark, and reads as one.
        let old: Record = serde_json::from_str(r#"{"day":3,"provider":"x","provider_name":"Sales","model":"opus"}"#)
            .expect("an old record");
        assert!(old.provider_mark.is_empty());
    }

    #[test]
    fn days_become_dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(19_723), (2024, 1, 1));
        assert_eq!(civil(19_782), (2024, 2, 29), "a leap day");
        assert_eq!(civil(20_767), (2026, 11, 10));
        assert_eq!((weekday(0), weekday(3), weekday(20_767)), (4, 0, 2), "Thursday, Sunday, Tuesday");
        assert_eq!(day_of(20_767 * DAY + 5), 20_767);
    }
}
