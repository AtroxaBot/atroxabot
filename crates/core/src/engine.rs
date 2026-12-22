//! The agent loop for API connections (Anthropic's Messages API, OpenAI's
//! Responses API and any OpenAI-compatible gateway): ask the model, run the
//! tools it calls, hand back their results, and go on until it answers
//! without calling any. Beside the workspace's tools the engine answers
//! its own: a task list (`todo`), questions to the user (`ask`) and
//! subagents (`agent`), which do their work in a conversation of their own,
//! side by side.
//!
//! Whatever the engine, a turn is reported as the same [`AgentEvent`]s, and
//! [`Session::apply`] turns those into the saved transcript, so the app
//! shows a Claude Agent session and an API session the same way.
//!
//! Token discipline: the system prompt (rendered once and kept with the
//! session) and tool list never change within a session and history is only
//! ever appended to, so every request reuses the provider's prompt cache and
//! a model's kept reasoning stays valid; tool outputs are bounded
//! (`tools.rs`); a reply goes back as it arrived where its wire can take it;
//! and a conversation that nears the model's context is summarised, by the
//! server on Anthropic's own API and by a request of ours elsewhere, asked
//! the way the turn's own requests are so that the provider reads the
//! conversation from its cache.
//!
//! A turn is not given up on lightly. A request that failed is sent again
//! ([`RETRIES`]), and so is a reply that broke off after it began: what it
//! showed is taken back ([`AgentEvent::TakenBack`]) rather than left in the
//! conversation half-said. A reply cut off at the model's output limit is
//! carried on from ([`CUT_OFF_NOTE`]), and one that says and does nothing
//! is asked for once more.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use atroxabot_cli::lock;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent::{Autonomy, FOLLOW_UP};
use crate::attach;
use crate::client::{Client, Model};
use crate::error::Error;
use crate::lead;
use crate::mcp::{McpHub, McpTool};
use crate::responses::{
    Completion, InputItem, Picture, ResponseRequest, Role, StreamEvent, ToolCall, ToolSpec, Usage, Wire,
};
use crate::session::{Block, ContextPart, Entry, Reply, Sender, Session, Spending, Spent, ToolUse};
use crate::tools::{self, Risk, Workspace};

/// Most model requests one turn may make before it is stopped.
const MAX_ROUNDS: usize = 200;
/// Most tool calls of one reply that run at the same time.
const SIDE_BY_SIDE: usize = 8;
/// Waits before a failed request is sent again, one per failure: about
/// three minutes in all, which outlasts a rate limit counted by the minute.
#[cfg(not(test))]
const RETRIES: [Duration; 6] = [
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(30),
    Duration::from_mins(1),
    Duration::from_mins(1),
];
/// The same waits, at the pace of a test.
#[cfg(test)]
const RETRIES: [Duration; 6] = [Duration::from_millis(5); 6];
/// How often a reply that broke off after it began is asked for again:
/// each time costs what it had written.
const BROKEN: usize = 2;
/// Waits before a web search that was too busy to answer is asked again:
/// its limit is counted by the second.
#[cfg(not(test))]
const SEARCH_WAITS: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(3)];
/// The same waits, at the pace of a test.
#[cfg(test)]
const SEARCH_WAITS: [Duration; 2] = [Duration::from_millis(5); 2];
/// How many replies in a row may be cut off at the model's output limit
/// before the turn ends.
const CUT_OFFS: usize = 3;
/// What a reply that was cut off at the model's output limit ends with.
const CUT_OFF: &str = "The reply was cut off at the model's output limit.";
/// What the model reads after such a reply, in the next request and in
/// every one after it.
const CUT_OFF_NOTE: &str = "(Your reply was cut off there, at the output limit. What it was still writing is \
    lost, and a tool call it had begun did not run. Go on from where it stops without repeating it, in smaller \
    steps: write a long file in parts.)";
/// What a reply that said and did nothing ends with, once asking again did not help.
const NOTHING: &str = "The model answered nothing. Say \"continue\" to ask it again.";
/// How full the context may get before the conversation is summarised.
const COMPACT_AT: f64 = 0.75;
/// What an unanswered tool call is answered with when history is replayed.
const INTERRUPTED: &str = "The call was interrupted before it finished.";
/// The engine's own tools: the task list, questions, subagents.
const TODO: &str = "todo";
const ASK: &str = "ask";
const AGENT: &str = "agent";
/// The tool the app's question card answers (Claude's name for a question).
pub const QUESTION_TOOL: &str = "AskUserQuestion";
/// Most subagents that work at the same time.
const SUBAGENTS: usize = 4;
/// Most model requests one subagent may make.
const SUB_ROUNDS: usize = 80;
/// What a subagent is told before its brief.
const SUBAGENT_NOTE: &str = "(You are a subagent: another agent started you with the brief below and sees only \
    your final message. Do the work with your tools, then answer with everything it needs: what you found or did, \
    with paths and names. You cannot ask the user anything, keep a task list or start subagents.)";
/// How the ids of Anthropic's server tool calls start (never one of ours to answer).
const SERVER_CALL: &str = "server-";
/// What a message that came with pictures says to a model that takes none.
const NAMED_ONLY: &str = "\n(You cannot look at pictures: those attached are only named here. Tell the user.)";
/// What a result that showed a picture says once the model turned out to take none.
const UNSEEN: &str = "\n(This model cannot look at pictures: it was not shown.)";
/// What follows a summary made while the agent was at work.
const CARRY_ON: &str = "\n\n(The conversation was summarised to make room while you worked: carry on from where \
    the summary leaves off.)";

/// What the app tells the model to write when it summarises a conversation.
const SUMMARY_PROMPT: &str = "The conversation is getting long. Write a summary of it to continue from, for \
    yourself: what the user wants, what was decided, what you did (files, commands, results), what is still open, \
    and anything the user said about how they want things done. Be specific: names, paths and numbers. Write only \
    the summary, and call no tools.";

/// An update from a running turn, the same for every engine.
#[derive(Debug, Clone, PartialEq)]
pub enum AgentEvent {
    /// The model began a response.
    ReplyStarted,
    /// A turn is under way, one Claude Code started by itself included
    /// (after a task sent to the background ended); nothing to record yet.
    Working,
    /// More of its answer.
    Text(String),
    /// More of its reasoning.
    Thinking(String),
    /// The response being written is taken back, with what it showed: it
    /// failed before it was whole and is asked for again.
    TakenBack,
    /// It called a tool; the result follows in [`AgentEvent::ToolResult`].
    ToolCall(ToolUse),
    /// A tool call's result shows the model a picture; its
    /// [`AgentEvent::ToolResult`] follows.
    ToolPicture {
        /// The call's id.
        id: String,
        /// The picture.
        picture: Picture,
    },
    /// A tool call finished.
    ToolResult {
        /// The call's id.
        id: String,
        /// What it returned, or why it failed.
        output: String,
        /// Whether it failed or was refused.
        is_error: bool,
    },
    /// Something a subagent said or did: `event` (text, reasoning or a tool
    /// call) belongs inside the tool call `parent` that started it.
    Sub {
        /// The id of the tool call that started the subagent.
        parent: String,
        /// What it said or did.
        event: Box<AgentEvent>,
    },
    /// What the subagent started by the tool call `id` is doing now, or how it ended.
    Activity {
        /// The tool call's id.
        id: String,
        /// One line on it.
        text: String,
    },
    /// A task the agent's process runs in the background that is no
    /// subagent (a command, a monitor) started or ended. It lives only as
    /// long as that process: nothing of it is kept in the session.
    Background {
        /// The id of the tool call that started it.
        id: String,
        /// What it was started for; empty when not said, and on its end.
        what: String,
        /// Whether it ended.
        ended: bool,
    },
    /// The subagents the agent's process runs outside a turn's wait (sent to
    /// the background, or taken up again by a message to them), by the call
    /// that started each, oldest first: what was said before is replaced.
    /// Only a process that can say this sends it, at each change and at the
    /// start of each of its turns; it lives as long as that process.
    Subagents(Vec<String>),
    /// The response is complete.
    ReplyEnded {
        /// The reply as its wire sent it, to replay; empty for the account engines.
        raw: Vec<Value>,
        /// The wire `raw` came by.
        wire: Wire,
        /// The model that wrote it.
        model: String,
        /// What it used.
        usage: Usage,
        /// Its cost in USD, when known.
        cost: f64,
        /// Why it ended badly; empty when it finished.
        problem: String,
    },
    /// What the turn that is ending used in all, said just before its [`AgentEvent::ReplyEnded`] by an
    /// engine whose reply is a whole turn of many requests.
    Spent {
        /// What every request of the turn used, by model, those of its subagents included
        /// ([`Reply::spent`]).
        turn: Vec<Spent>,
        /// What the engine has counted for the session in all, where it keeps such a count
        /// ([`Session::metered`]); empty where it keeps none.
        total: Vec<Spent>,
    },
    /// What the turn under way used so far, said as it goes by an engine whose reply is a whole turn
    /// of many requests, each time that changes ([`Session::spending`]). The turn's end says it for
    /// good ([`AgentEvent::Spent`], [`AgentEvent::ReplyEnded`]).
    Spending {
        /// The latest request's counts: how full the context is by now.
        context: Usage,
        /// What the turn's requests used so far, by model, those of its subagents included; empty
        /// where the engine counts them only when the turn ends.
        turn: Vec<Spent>,
    },
    /// What came before was summarised to this: up to the latest prompt, or with the turn's own work once
    /// that is under way.
    Summarized(String),
    /// An account's engine summarised its own conversation to make room.
    Compacted,
    /// The agent's lead calls one of the app's own tools ([`crate::lead`]): the app does it, and
    /// answers under the call's `id` with [`Verdict::Answer`], or [`Verdict::Refuse`] for a call that failed.
    Host {
        /// What the answer refers to.
        id: String,
        /// The tool, by its own name ([`crate::lead::NAMES`]).
        name: String,
        /// Its arguments as JSON text.
        input: String,
    },
    /// A tool call needs the user's approval: answer with a [`Verdict`].
    Permission(Ask),
    /// A pending approval is no longer needed.
    PermissionGone(String),
    /// A passing note on what is happening (a retry, a compaction).
    Status(String),
    /// A line to keep between the messages (the context was summarised).
    Note(String),
    /// How many tokens the model's context holds.
    Window(u64),
    /// Where the account's plan limits stand.
    Limits(Limits),
    /// The account's usage limit stopped the turn, which ends next. When
    /// the limit lifts is in the account's [`Limits`], if its provider said.
    LimitReached,
    /// What the context holds, by kind (system prompt, tools, messages, …).
    Context(Vec<ContextPart>),
    /// The tool call `id` was not run: a rule, the permission mode or auto mode's classifier said no
    /// ([`ToolUse::denied`]).
    Denied(String),
    /// The session goes on with this model: its provider put it in the place of the one chosen (it
    /// declined a request). It is the session's model from now on ([`Session::model`]).
    Model(String),
    /// The commands and skills a message can start with, as the agent's process offers them in the
    /// session's folder: each its name and a line on it. Not kept in the session.
    Commands(Vec<(String, String)>),
    /// What a Claude account's process says the account offers as it starts: its models as Claude Code
    /// lists them now, and its version. Newer than what the app was told when it last asked: Claude
    /// Code's list changes while the app runs. Not kept in the session.
    Offer {
        /// The models, the default first.
        models: Vec<crate::ClaudeModel>,
        /// Claude Code's version.
        version: String,
    },
    /// The account engine's own id of the conversation, to resume it later.
    Remote(String),
    /// The engine's own id of the message it just wrote, in its record of the conversation
    /// ([`crate::session::Reply::mark`]): where a fork made after the reply cuts that record.
    Mark(String),
    /// The turn took in a message the user sent while it ran: the model
    /// reads it here, after its latest tool results, and carries on.
    FollowUp {
        /// The id it was sent under ([`FollowUp::id`]).
        id: String,
        /// What the user wrote.
        text: String,
        /// The app's line before it, for the model; empty when there is none.
        note: String,
        /// The files that go with it.
        files: Vec<String>,
        /// Who wrote it.
        by: Sender,
    },
    /// The answer to asking for a message back that the engine was handed and had not read
    /// ([`Control::take_back`], [`crate::ClaudeAgent::take_back`]).
    Returned {
        /// The id it was sent under ([`FollowUp::id`]).
        id: String,
        /// Whether it is back, and never read. If not, the engine has it.
        back: bool,
    },
    /// How many messages the user sent during the turn are still to be
    /// answered, in turns of their own that follow at once. Comes just
    /// before [`AgentEvent::TurnEnded`], and only when there are some.
    Queued(u64),
    /// Something went wrong outside the conversation that nothing else shows (a plugin that did not load):
    /// told to the user, not kept in the session.
    Warning(String),
    /// What the user may write next, as the account's own tool guesses it
    /// (Claude Code by itself, Codex when asked). Comes a moment after
    /// [`AgentEvent::TurnEnded`], and not after every turn; nothing of it is
    /// kept in the session.
    Suggestion(String),
    /// What a guess at the next message used, of an engine that says so
    /// (Codex), whether or not a guess came of it. It is no part of a reply:
    /// only the statistics count it.
    Guessed {
        /// The model that guessed.
        model: String,
        /// The tokens of its one request.
        usage: Usage,
    },
    /// What a request that is no reply of the conversation used: one that
    /// summarised it, or one whose reply was taken back after it was whole.
    /// Only the statistics count it.
    Aside {
        /// The model that was asked.
        model: String,
        /// The tokens of its one request.
        usage: Usage,
        /// Its cost in USD, when known.
        cost: f64,
    },
    /// The turn is over; `problem` says why if it did not end well.
    TurnEnded {
        /// What went wrong, if anything.
        problem: Option<String>,
    },
    /// The account engine's process ended, and why when nobody asked it to; the next message starts it again.
    Disconnected(Option<String>),
    /// The system prompt the session's API engine was started with, kept
    /// with the session from its first turn ([`Session::system`]).
    System(String),
    /// What the session's account engine was told of the agent's notes at
    /// its first start, kept with the session ([`Session::memory`]).
    Memory(String),
    /// Until when the provider keeps the conversation in its prompt cache,
    /// in Unix seconds, as far as the engine can tell: every request that
    /// reads it keeps it that much longer ([`Session::cached_until`]).
    Cached(u64),
    /// Anthropic refused the reasoning kept with the replies (the
    /// conversation changed under it): they go back as plain text and calls
    /// from now on.
    ForgetReplays,
    /// The provider refused a picture: the model cannot look at any. The
    /// pictures results showed are taken out, each result saying so, and
    /// none is shown from now on ([`Session::blind`]): those the user
    /// attached go as their paths.
    Blind,
    /// DeepSeek refused the reasoning that went back to it with the
    /// conversation: it is asked not to think from now on, which takes none
    /// back ([`Session::unthinking`]).
    Unthinking,
}

/// A message the user sent while a turn was running, for the engine to
/// read at its next step.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FollowUp {
    /// Its id, which the app follows it by until the turn takes it in.
    pub id: String,
    /// What the user wrote.
    pub text: String,
    /// The files that go with it.
    pub files: Vec<String>,
    /// Who wrote it, when that is not the user.
    pub by: Sender,
}

impl FollowUp {
    /// What the model is told before a message that is not the user's; empty for one that is, which
    /// each engine introduces in its own way.
    pub(crate) fn note(&self) -> &'static str {
        if self.by == Sender::Lead { lead::FROM_LEAD_MEANWHILE } else { "" }
    }

    /// That a turn took it in, of an engine that introduces the user's messages itself.
    pub(crate) fn taken(self) -> AgentEvent {
        let note = self.note().to_owned();
        let Self { id, text, files, by } = self;
        AgentEvent::FollowUp { id, text, note, files, by }
    }

    /// The words as an engine takes them that is sent nothing else beside them.
    pub(crate) fn told(&self) -> String {
        if self.note().is_empty() { self.text.clone() } else { format!("{}\n\n{}", self.note(), self.text) }
    }
}

/// Where an account's plan limits stand, as its provider reports them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limits {
    /// When this was last reported, in Unix seconds.
    pub at: u64,
    /// Whether the account can go on: `allowed`, `allowed_warning` or `rejected`.
    pub status: String,
    /// When the limit that was hit lifts, in Unix seconds; 0 when not said.
    pub resets: u64,
    /// The window that refused the account, by its name (`five_hour`, a model's own week), where the provider
    /// said which; empty otherwise. A model's own week stops only that model.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub kind: String,
    /// Each window of the plan.
    pub windows: Vec<LimitWindow>,
}

/// One window of a plan's limits.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LimitWindow {
    /// What the provider calls it: `five_hour`, `seven_day`, ...
    pub name: String,
    /// How much of it is used, `0..=1`.
    pub used: f64,
    /// When it starts over, in Unix seconds; 0 when not said.
    pub resets: u64,
    /// What the provider calls what it counts, where its name does not
    /// say: the model of a week of its own ("Fable"). Empty otherwise.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
}

/// A tool call waiting for the user's approval.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ask {
    /// What a [`Verdict`] refers to.
    pub id: String,
    /// The tool.
    pub tool: String,
    /// Its arguments as JSON text.
    pub input: String,
    /// The path, command or address it is about.
    pub summary: String,
    /// Why it needs approval, when the engine says.
    pub reason: String,
    /// The tool call it is about, when the engine says: a no marks it as not run ([`ToolUse::denied`]).
    pub call: String,
    /// Whether "always allow" can stop the engine asking about this kind of call again. Claude Code says
    /// so by offering a rule to save, and offers none where saving one would not allow the call again.
    pub always: bool,
    /// What "always allow" covers, when it is more than this very call: `git add`. Empty otherwise.
    pub scope: String,
    /// Who asks, when it is not the agent: the MCP server whose question this is. Its words (`reason`,
    /// the questions) are that server's, not the agent's.
    pub from: String,
    /// The page a yes opens, for a server that asks the user to open one (to sign in, say); a yes is
    /// then [`Verdict::Allow`]. Empty otherwise.
    pub link: String,
}

/// What a question the user put away without answering it tells the model.
pub const DISMISSED: &str = "The user dismissed the question without answering it.";

/// The user's answer to an [`Ask`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Run it.
    Allow,
    /// Run it, and stop asking about this kind of call in this session.
    AllowAlways,
    /// Run it with this input instead (JSON text): the user's answers to a question.
    Answer(String),
    /// Do not run it; the text is why, in the user's words (or [`DISMISSED`]), for the model to read.
    Deny(String),
    /// Do not run it; the text is all the model reads: the agent's lead said no, or a call of the
    /// lead's own tools ([`AgentEvent::Host`]) failed.
    Refuse(String),
}

impl Session {
    /// Records what `event` adds to the conversation. Events that are not
    /// part of the transcript (approvals, status notes) change nothing.
    pub fn apply(&mut self, event: &AgentEvent) {
        match event {
            AgentEvent::ReplyStarted => self.entries.push(Entry::Reply(Arc::default())),
            AgentEvent::Text(more) => self.with_reply(|reply| match reply.blocks.last_mut() {
                Some(Block::Text { text }) => text.push_str(more),
                _ => reply.blocks.push(Block::Text { text: more.clone() }),
            }),
            AgentEvent::Thinking(more) => self.with_reply(|reply| match reply.blocks.last_mut() {
                Some(Block::Thinking { text }) => text.push_str(more),
                _ => reply.blocks.push(Block::Thinking { text: more.clone() }),
            }),
            AgentEvent::TakenBack => {
                if matches!(self.entries.last(), Some(Entry::Reply(_))) {
                    self.entries.pop();
                }
            }
            AgentEvent::ToolCall(call) => self.with_reply(|reply| reply.blocks.push(Block::Tool(call.clone()))),
            AgentEvent::ToolPicture { id, picture } => {
                if let Some(call) = self.find_tool(id) {
                    call.picture = Some(picture.clone());
                }
            }
            AgentEvent::ToolResult { id, output, is_error } => {
                if let Some(call) = self.find_tool(id) {
                    call.output = Some(output.clone());
                    call.is_error = *is_error;
                }
            }
            AgentEvent::Sub { parent, event } => {
                let Some(call) = self.find_tool(parent) else { return };
                // Its words and reasoning arrive a piece at a time, as the agent's own do.
                match (event.as_ref(), call.sub.last_mut()) {
                    (AgentEvent::Text(more), Some(Block::Text { text }))
                    | (AgentEvent::Thinking(more), Some(Block::Thinking { text })) => text.push_str(more),
                    (AgentEvent::Text(text), _) => call.sub.push(Block::Text { text: text.clone() }),
                    (AgentEvent::Thinking(text), _) => call.sub.push(Block::Thinking { text: text.clone() }),
                    (AgentEvent::ToolCall(inner), _) => call.sub.push(Block::Tool(inner.clone())),
                    _ => return,
                }
            }
            AgentEvent::Activity { id, text } => {
                let Some(call) = self.find_tool(id) else { return };
                call.activity = headline(text);
            }
            AgentEvent::Note(text) => self.entries.push(Entry::Note { text: text.clone() }),
            AgentEvent::Window(window) => self.window = *window,
            // Not a change to the conversation: a note says it.
            AgentEvent::Compacted => {
                self.introduce_again();
                return;
            }
            // Not a change to the conversation: what it fills is only noted.
            AgentEvent::Context(parts) => {
                self.context.clone_from(parts);
                return;
            }
            AgentEvent::Cached(until) => {
                self.cached_until = *until;
                return;
            }
            // Not a change to the conversation: what the turn uses is only noted, until its end counts it.
            AgentEvent::Spending { context, turn } => {
                self.spending.context = *context;
                self.spending.turn.clone_from(turn);
                return;
            }
            AgentEvent::ReplyEnded { raw, wire, model, usage, cost, problem } => {
                // Counted on the reply from here on.
                self.spending = Spending::default();
                self.with_reply(|reply| {
                    reply.raw.clone_from(raw);
                    reply.wire = *wire;
                    reply.model.clone_from(model);
                    reply.usage = *usage;
                    reply.cost = *cost;
                    reply.problem.clone_from(problem);
                    reply.at = crate::session::unix_now();
                });
            }
            AgentEvent::Spent { turn, total } => {
                if !total.is_empty() {
                    self.metered.clone_from(total);
                }
                self.with_reply(|reply| reply.spent.clone_from(turn));
            }
            AgentEvent::Summarized(text) => {
                self.entries.insert(self.summary_end(), Entry::Summary { text: text.clone() });
                // What was refused of the conversation goes back no more: it may think again.
                self.unthinking = false;
                self.introduce_again();
            }
            AgentEvent::Unthinking => self.unthinking = true,
            AgentEvent::System(text) => self.system.clone_from(text),
            AgentEvent::Memory(text) => self.memory = Some(text.clone()),
            AgentEvent::ForgetReplays => {
                // Only a reply that has something to forget is touched: the others stay shared with
                // what was last saved of them.
                for entry in &mut self.entries {
                    if let Entry::Reply(reply) = entry
                        && reply.wire == Wire::Messages
                        && !reply.raw.is_empty()
                    {
                        Arc::make_mut(reply).raw.clear();
                    }
                }
            }
            AgentEvent::Blind => {
                fn unseen(blocks: &mut [Block]) {
                    for block in blocks {
                        if let Block::Tool(call) = block {
                            if call.picture.take().is_some()
                                && let Some(output) = &mut call.output
                            {
                                output.push_str(UNSEEN);
                            }
                            unseen(&mut call.sub);
                        }
                    }
                }
                self.blind = true;
                // Only a reply that showed a picture is touched: the others stay shared with what was
                // last saved of them.
                for entry in &mut self.entries {
                    if let Entry::Reply(reply) = entry
                        && shown(&reply.blocks)
                    {
                        unseen(&mut Arc::make_mut(reply).blocks);
                    }
                }
            }
            AgentEvent::Remote(id) => {
                // Another conversation of the engine's: the marks of what was said before are not its own.
                if self.remote != *id {
                    self.marks_from = self.entries.len();
                }
                self.remote.clone_from(id);
                // The engine has a conversation of its own now: what it was copied from is not asked for again.
                self.fork = None;
            }
            // Not a change to the conversation: where the reply being written stands is only noted.
            AgentEvent::Mark(mark) => {
                if let Some(Entry::Reply(reply)) = self.entries.last_mut() {
                    Arc::make_mut(reply).mark.clone_from(mark);
                }
                return;
            }
            AgentEvent::Denied(id) => {
                let Some(call) = self.find_tool(id) else { return };
                call.denied = true;
            }
            AgentEvent::Model(model) => self.model.clone_from(model),
            AgentEvent::FollowUp { text, note, files, by, .. } => {
                let (text, note, files) = (text.clone(), note.clone(), files.clone());
                self.entries.push(Entry::User { text, note, files, by: *by });
            }
            AgentEvent::Queued(_)
            | AgentEvent::Returned { .. }
            | AgentEvent::Commands(_)
            | AgentEvent::Offer { .. }
            | AgentEvent::Background { .. }
            | AgentEvent::Subagents(_)
            | AgentEvent::Suggestion(_)
            | AgentEvent::Guessed { .. }
            | AgentEvent::Aside { .. }
            | AgentEvent::Warning(_)
            | AgentEvent::Working
            | AgentEvent::Host { .. }
            | AgentEvent::Permission(_)
            | AgentEvent::PermissionGone(_)
            | AgentEvent::Status(_)
            | AgentEvent::Limits(_)
            | AgentEvent::LimitReached
            | AgentEvent::Disconnected(_) => return,
            // A turn that ended without its reply's end leaves no count behind.
            AgentEvent::TurnEnded { problem } => {
                self.spending = Spending::default();
                if problem.is_some() {
                    self.introduce_again();
                }
                return;
            }
        }
        self.updated = crate::session::unix_now();
    }

    /// Changes the reply being written: the last entry, started if it is not one.
    fn with_reply(&mut self, change: impl FnOnce(&mut Reply)) {
        if !matches!(self.entries.last(), Some(Entry::Reply(_))) {
            self.entries.push(Entry::Reply(Arc::default()));
        }
        if let Some(Entry::Reply(reply)) = self.entries.last_mut() {
            change(Arc::make_mut(reply));
        }
    }

    /// Whether the latest prompt is being (or was) answered: a reply with
    /// something in it follows it.
    #[must_use]
    pub fn working(&self) -> bool {
        let prompt = self.entries.iter().rposition(|e| matches!(e, Entry::User { .. })).map_or(0, |at| at + 1);
        self.entries
            .get(prompt..)
            .unwrap_or_default()
            .iter()
            .any(|entry| matches!(entry, Entry::Reply(reply) if !reply.blocks.is_empty()))
    }

    /// Where a summary made now ends, and so goes: before the prompt being
    /// answered, which it does not cover; once the work on it is under way,
    /// after everything.
    fn summary_end(&self) -> usize {
        if self.working() {
            self.entries.len()
        } else {
            self.entries.iter().rposition(|e| matches!(e, Entry::User { .. })).unwrap_or(self.entries.len())
        }
    }

    /// Adds the user's message, naming the session after the first one.
    pub fn prompt(&mut self, text: &str, note: &str) {
        if self.title.is_empty() {
            let line = text.lines().find(|line| !line.trim().is_empty()).unwrap_or_default().trim();
            self.title = line.chars().take(60).collect();
        }
        self.told(Sender::User, text, note);
    }

    /// Adds a message that may be another's than the user's: such a one names no session.
    pub fn told(&mut self, by: Sender, text: &str, note: &str) {
        self.entries.push(Entry::User { text: text.to_owned(), note: note.to_owned(), files: Vec::new(), by });
        self.updated = crate::session::unix_now();
    }
}

/// Lets the app stop a turn, answer its approvals and hand it the user's
/// follow-ups from another thread.
#[derive(Debug, Clone)]
pub struct Control {
    cancel: Arc<AtomicBool>,
    verdicts: mpsc::Sender<(String, Verdict)>,
    follow_ups: Arc<Mutex<Vec<FollowUp>>>,
}

impl Control {
    /// A control and the receiving end the turn listens on.
    #[must_use]
    pub fn new() -> (Self, Inbox) {
        let (verdicts, inbox) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let follow_ups = Arc::default();
        let control = Self { cancel: Arc::clone(&cancel), verdicts, follow_ups: Arc::clone(&follow_ups) };
        let inbox = Inbox { cancel, verdicts: Mutex::new(inbox), answered: Mutex::default(), follow_ups };
        (control, inbox)
    }

    /// Hands the turn a message the user sent while it runs. It reads it
    /// after the tool calls in progress, as an [`AgentEvent::FollowUp`]; one
    /// it never reached is not reported, and the app sends it again.
    pub fn follow_up(&self, message: FollowUp) {
        lock(&self.follow_ups).push(message);
    }

    /// Takes the follow-up `id` back, if the turn has not read it yet; whether it did.
    #[must_use]
    pub fn take_back(&self, id: &str) -> bool {
        let mut waiting = lock(&self.follow_ups);
        let before = waiting.len();
        waiting.retain(|message| message.id != id);
        waiting.len() < before
    }

    /// Stops the turn: the request is dropped and a running command killed.
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Answers the approval `id`.
    pub fn decide(&self, id: &str, verdict: Verdict) {
        // Fails only if the turn is already over.
        let _ = self.verdicts.send((id.to_owned(), verdict));
    }
}

/// The turn's end of a [`Control`]. Subagents working side by side share
/// it: each waits for the answers to its own approvals.
#[derive(Debug)]
pub struct Inbox {
    cancel: Arc<AtomicBool>,
    verdicts: Mutex<mpsc::Receiver<(String, Verdict)>>,
    /// Answers that came in while another approval was being waited for.
    answered: Mutex<HashMap<String, Verdict>>,
    follow_ups: Arc<Mutex<Vec<FollowUp>>>,
}

impl Inbox {
    fn stopped(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// The follow-ups handed over so far, oldest first; they are the turn's from here on.
    fn take_follow_ups(&self) -> Vec<FollowUp> {
        std::mem::take(&mut *lock(&self.follow_ups))
    }

    /// Waits for the answer to approval `id`; `None` if the turn was stopped.
    fn verdict(&self, id: &str) -> Option<Verdict> {
        loop {
            if self.stopped() {
                return None;
            }
            {
                let verdicts = lock(&self.verdicts);
                let mut answered = lock(&self.answered);
                let mut gone = false;
                loop {
                    match verdicts.try_recv() {
                        Ok((answering, verdict)) => {
                            answered.insert(answering, verdict);
                        }
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            gone = true;
                            break;
                        }
                    }
                }
                if let Some(verdict) = answered.remove(id) {
                    return Some(verdict);
                }
                if gone {
                    return None;
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Sleeps for `wait` unless the turn is stopped first; `false` if it was.
    fn pause(&self, wait: Duration) -> bool {
        let until = Instant::now() + wait;
        while Instant::now() < until {
            if self.stopped() {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        !self.stopped()
    }
}

/// Everything a turn through an API needs.
#[derive(Debug, Clone)]
pub struct ApiEngine {
    /// The provider.
    pub client: Client,
    /// Model identifier.
    pub model: String,
    /// Reasoning effort, when the agent sets one.
    pub effort: Option<String>,
    /// The session's system prompt: the one it was started with
    /// ([`Session::system`]), or for its first turn a new one.
    pub system: String,
    /// Where the agent works.
    pub workspace: Workspace,
    /// How much it may do without asking.
    pub autonomy: Autonomy,
    /// Let Claude use Anthropic's web search and fetch.
    pub web: bool,
    /// The model's prices and context window, when the provider lists them.
    pub pricing: Option<Model>,
    /// Tools approved for the rest of the session, shared between its turns.
    pub approved: Arc<Mutex<HashSet<String>>>,
    /// The user's MCP servers, whose tools the model is offered too.
    pub mcp: Option<McpHub>,
}

/// The engine's own tools, beside the workspace's: a task list, questions
/// to the user, and subagents. Their names and descriptions, in a fixed
/// order like the workspace's (see [`tools::definitions`]).
#[must_use]
pub fn engine_tools() -> Vec<(&'static str, &'static str, Value)> {
    let text = |description: &str| json!({ "type": "string", "description": description });
    let object = |properties: Value, required: &[&str]| json!({ "type": "object", "properties": properties, "required": required, "additionalProperties": false });
    let todo = object(
        json!({
            "content": text("The task, as an order: `Fix the parser`."),
            "status": { "type": "string", "enum": ["pending", "in_progress", "completed"] },
            "activeForm": text("The same while it is being done: `Fixing the parser`."),
        }),
        &["content", "status"],
    );
    let option = object(
        json!({ "label": text("The choice, in one to five words."), "description": text("What picking it means.") }),
        &["label"],
    );
    let question = object(
        json!({
            "question": text("The question, ending with a question mark."),
            "header": text("A word or two for it, at most 12 characters."),
            "options": { "type": "array", "description": "Two to four choices; the user can also answer in their own words.", "items": option },
            "multiSelect": { "type": "boolean", "description": "Whether several choices may be picked." },
        }),
        &["question", "header", "options"],
    );
    vec![
        (
            TODO,
            "Keep your task list, for work of three or more steps; the user sees it beside the conversation. Send the whole list every time, each task with its status. Mark a task in progress when you start it and completed as soon as it is done, one in progress at a time.",
            object(json!({ "todos": { "type": "array", "items": todo } }), &["todos"]),
        ),
        (
            ASK,
            "Ask the user when a decision is theirs to make, or when they ask you to interview them: one to four questions, each with a few options to pick from. Waits for their answers. Do not ask what you can find out yourself.",
            object(json!({ "questions": { "type": "array", "items": question } }), &["questions"]),
        ),
        (
            AGENT,
            "Start a subagent: a copy of you with a fresh context and your tools (no questions, task list or subagents of its own), which works on a brief and answers with what it found or did. Use it for broad searches and for pieces of work that do not depend on each other; several started in one reply work side by side. Its work does not fill your context, only its answer does. It knows nothing of this conversation: give it a complete brief.",
            object(
                json!({
                    "description": text("What it is for, in three to five words."),
                    "prompt": text("The brief: the goal, what you already know, where to look, and what to answer with."),
                }),
                &["description", "prompt"],
            ),
        ),
    ]
}

/// The tools a session's requests offer, in the order they always come:
/// the app's own, the skills', then those of the user's MCP servers.
struct Offered {
    /// The workspace's tools and the engine's own.
    definitions: Vec<(&'static str, &'static str, Value)>,
    /// The tool that reads a skill, when the session has skills.
    skill: Option<(String, Value)>,
    /// The tools of the user's MCP servers.
    remote: Vec<McpTool>,
}

impl Offered {
    /// The tools as a request names them.
    fn specs(&self) -> Vec<ToolSpec<'_>> {
        self.definitions
            .iter()
            .map(|(name, description, parameters)| ToolSpec { name, description, parameters })
            .chain(self.skill.iter().map(|(description, parameters)| ToolSpec {
                name: crate::skills::TOOL,
                description,
                parameters,
            }))
            .chain(self.remote.iter().map(|tool| ToolSpec {
                name: &tool.name,
                description: &tool.description,
                parameters: &tool.schema,
            }))
            .collect()
    }
}

impl ApiEngine {
    /// Runs one turn: answers the latest prompt in `session`, applying every
    /// event to it and passing it to `emit`. Blocks until the turn ends;
    /// always ends with [`AgentEvent::TurnEnded`].
    pub fn run(&self, session: &mut Session, inbox: &Inbox, emit: &mut dyn FnMut(AgentEvent)) {
        let mut emit = |session: &mut Session, event: AgentEvent| {
            session.apply(&event);
            emit(event);
        };
        let problem = self.turn(session, inbox, &mut emit).err();
        // The app reads a turn's failure on its reply. One that no reply says (the context was
        // full before a reply began, or the turn made its last step) gets a reply to say it.
        let said = matches!(session.entries.last(), Some(Entry::Reply(reply)) if !reply.problem.is_empty());
        if let Some(problem) = problem.as_deref().filter(|_| !said && !inbox.stopped()) {
            emit(session, AgentEvent::ReplyStarted);
            emit(session, ended(problem));
        }
        emit(session, AgentEvent::Status(String::new()));
        emit(session, AgentEvent::TurnEnded { problem });
    }

    /// Sets the turn up (its system prompt kept with the session, its tools)
    /// and does its work; `Err` carries what to tell the user.
    fn turn(
        &self,
        session: &mut Session,
        inbox: &Inbox,
        emit: &mut dyn FnMut(&mut Session, AgentEvent),
    ) -> Result<(), String> {
        // Rendered once and kept: a prompt that changed under earlier replies
        // would cost the cache, and Claude's reasoning with it.
        if session.system != self.system {
            emit(session, AgentEvent::System(self.system.clone()));
        }
        let offered = self.offered(session, emit);
        let specs = offered.specs();
        let Offered { definitions, skill, remote } = &offered;
        // How much of each kind the request holds, in characters: what tells its tokens apart.
        let memory = [crate::agent::PROJECT_HEADING]
            .iter()
            .chain(&crate::notes::HEADINGS)
            .filter_map(|heading| self.system.find(heading))
            .min()
            .unwrap_or(self.system.len());
        let (prompt, notes) = self.system.split_at(memory);
        let (own, rest) = specs.split_at(definitions.len().min(specs.len()));
        let (skills, theirs) = rest.split_at(skill.iter().count().min(rest.len()));
        let fixed = [
            ("System prompt", prompt.chars().count()),
            ("System tools", spec_size(own)),
            ("MCP tools", spec_size(theirs)),
            ("Skills", spec_size(skills)),
            ("Memory files", notes.chars().count()),
        ];
        self.work(session, &specs, remote, inbox, emit, Some(&fixed))
    }

    /// The tools the session's requests offer, the same in every one of
    /// them: the list is part of what a provider caches.
    fn offered(&self, session: &mut Session, emit: &mut dyn FnMut(&mut Session, AgentEvent)) -> Offered {
        let mut remote = Vec::new();
        if let Some(hub) = &self.mcp {
            // Only the first turn waits for the servers to start.
            if hub.cold() {
                emit(session, AgentEvent::Status("Starting the MCP servers…".to_owned()));
            }
            let (tools, problems) = hub.tools();
            remote = tools;
            // A server that is down costs the agent its tools, not the turn.
            emit(session, AgentEvent::Status(problems.join(" ")));
        }
        let mut definitions: Vec<_> = tools::definitions().into_iter().chain(engine_tools()).collect();
        // A provider's own web search comes last: what stands before it is every session's.
        if self.client.searches() {
            definitions.push(crate::deepseek::search_tool());
        }
        // And a lead's after everything another session has.
        if session.lead.is_some() {
            definitions.extend(lead::definitions());
        }
        Offered {
            definitions,
            // The skills are those of the session's start, so the tool list stays as it was.
            skill: crate::skills::tool(&self.workspace.skills),
            remote,
        }
    }

    /// A request for a reply, shaped as every request of the session is:
    /// the same instructions, tools, effort and cache key around `input`.
    fn request<'a>(&'a self, input: &'a [InputItem], specs: &'a [ToolSpec<'a>], key: &'a str) -> ResponseRequest<'a> {
        ResponseRequest {
            model: &self.model,
            instructions: &self.system,
            reasoning: self.effort.as_deref(),
            input,
            tools: specs,
            web: self.web,
            cache_key: Some(key),
            // DeepSeek's own limit is too low to write a file of any size under.
            max_output: self
                .pricing
                .as_ref()
                .filter(|_| self.client.deepseek)
                .and_then(|model| crate::deepseek::output_cap(model.max_output_tokens)),
        }
    }

    /// What a request that used `usage` cost, in USD: the model's listed
    /// price, as its provider charges it at this hour.
    fn cost(&self, usage: Usage) -> f64 {
        self.cost_at(usage, crate::session::unix_now())
    }

    /// What a request that used `usage` cost at the time `at` (Unix seconds).
    fn cost_at(&self, usage: Usage, at: u64) -> f64 {
        self.pricing.as_ref().map_or(0.0, |model| model.cost(usage)) * self.client.price_factor(at)
    }

    /// Whether the model takes no pictures: its provider lists it without
    /// them, or refused one in this session.
    fn blind(&self, session: &Session) -> bool {
        self.workspace.blind || session.blind
    }

    /// What the user reads of a failure that ends the turn.
    fn tell(&self, error: &Error) -> String {
        if self.client.deepseek && matches!(error, Error::Api { status: 402, .. }) {
            return crate::deepseek::OUT_OF_BALANCE.to_owned();
        }
        error.report()
    }

    /// The loop of one conversation: ask the model, run the tools it calls,
    /// hand back their results, until it answers without calling any. A
    /// turn's (with its context's `fixed` parts: what it holds is reported,
    /// and the user's follow-ups are taken in) or a subagent's (`None`).
    fn work(
        &self,
        session: &mut Session,
        specs: &[ToolSpec<'_>],
        remote: &[McpTool],
        inbox: &Inbox,
        emit: &mut dyn FnMut(&mut Session, AgentEvent),
        fixed: Option<&[(&str, usize)]>,
    ) -> Result<(), String> {
        let nested = fixed.is_none();
        let mut window = self.window(session);
        // Summarising is tried once until a reply shows it helped.
        let mut may_compact = true;
        // How many replies in a row were cut off, and whether an empty one may still be asked for again:
        // both start over with a reply that is whole.
        let (mut cut_offs, mut may_ask_again) = (0, true);
        // What the calls just run cost beside tokens (a web search), in USD: the reply that reads
        // their results carries it. A turn that ends before another reply leaves it uncounted.
        let mut owed = 0.0;
        for _ in 0..if nested { SUB_ROUNDS } else { MAX_ROUNDS } {
            if inbox.stopped() {
                return Ok(());
            }
            // Anthropic's own API summarises on its side (see `messages.rs`).
            let full = window > 0 && session.context_tokens() as f64 > window as f64 * COMPACT_AT;
            if full && !self.client.first_party && may_compact {
                may_compact = false;
                // It still fits: asked as the turn asks, the provider reads it from its cache.
                self.compact(session, specs, inbox, emit, true)?;
            }
            let completion = match self.respond(session, specs, inbox, emit, nested) {
                Ok(Some(completion)) => completion,
                Ok(None) => return Ok(()),
                Err(e) if e.is_context_overflow() && may_compact => {
                    // A provider that says how large the window is is believed from now on.
                    if let Some(limit) = e.context_limit() {
                        window = limit;
                        if !nested {
                            emit(session, AgentEvent::Window(limit));
                        }
                    }
                    may_compact = false;
                    self.compact(session, specs, inbox, emit, false)?;
                    continue;
                }
                Err(e) => return Err(self.tell(&e)),
            };
            may_compact = true;
            // A reply that says and does nothing is no answer: it is asked for once more.
            let nothing = completion.incomplete.is_none()
                && completion.tool_calls.is_empty()
                && !completion.paused
                && says_nothing(session);
            if nothing && may_ask_again && !inbox.stopped() {
                may_ask_again = false;
                emit(session, AgentEvent::TakenBack);
                if !completion.usage.is_empty() {
                    let (model, usage) = (self.model.clone(), completion.usage);
                    emit(session, AgentEvent::Aside { model, usage, cost: self.cost(usage) });
                }
                continue;
            }
            let problem = match completion.incomplete.as_deref() {
                None if nothing => NOTHING.to_owned(),
                None => String::new(),
                Some("refusal") => "The model declined to answer this.".to_owned(),
                Some("max_output_tokens") => CUT_OFF.to_owned(),
                Some(other) => format!("The reply stopped early ({other})."),
            };
            // A cut-off reply's calls may be half-written: they never run,
            // and its blocks are not replayed (they would lack results).
            let finished = problem.is_empty();
            let calls = if finished { completion.tool_calls } else { Vec::new() };
            for call in &calls {
                let call = ToolUse {
                    id: call.call_id.clone(),
                    name: call.name.clone(),
                    input: call.arguments.clone(),
                    ..ToolUse::default()
                };
                emit(session, AgentEvent::ToolCall(call));
            }
            let cost = self.cost(completion.usage) + std::mem::take(&mut owed);
            let raw = if finished { completion.content } else { Vec::new() };
            emit(
                session,
                AgentEvent::ReplyEnded {
                    raw,
                    wire: self.client.wire(&self.model),
                    model: self.model.clone(),
                    usage: completion.usage,
                    cost,
                    problem: problem.clone(),
                },
            );
            // Anthropic keeps what a request wrote to or read from its cache for five minutes more; every
            // Messages request asks it to cache (`messages.rs`), whichever connection it goes through.
            if self.client.wire(&self.model).is_messages()
                && completion.usage.cached_tokens.saturating_add(completion.usage.cache_write_tokens) > 0
            {
                emit(session, AgentEvent::Cached(crate::session::unix_now() + API_CACHE_KEPT));
            }
            if let Some(fixed) = fixed {
                emit(session, AgentEvent::Context(context_parts(fixed, session.context_tokens())));
            }
            if !finished {
                // What was cut off at the output limit is carried on from: the next request tells
                // the model so (`history`), a few times in a row at most.
                if problem == CUT_OFF && cut_offs < CUT_OFFS && !inbox.stopped() {
                    cut_offs += 1;
                    continue;
                }
                return Err(problem);
            }
            (cut_offs, may_ask_again) = (0, true);
            if calls.is_empty() && !completion.paused {
                // What the user sent meanwhile is answered in this turn.
                if !nested && Self::take_follow_ups(session, inbox, emit) {
                    continue;
                }
                return Ok(());
            }
            self.run_calls(&calls, specs, remote, inbox, session, emit, (nested, &mut owed));
            // What the user sent while the tools ran goes after their results.
            if !nested {
                Self::take_follow_ups(session, inbox, emit);
            }
        }
        if nested {
            return Err(format!("The subagent stopped after {SUB_ROUNDS} steps without finishing."));
        }
        Err(format!("Stopped after {MAX_ROUNDS} steps in one turn. Say \"continue\" to let it go on."))
    }

    /// How many tokens the model's context holds, as far as known: as the
    /// provider lists it, or as an overflow said while the session talked
    /// to this model; 0 when not known.
    fn window(&self, session: &Session) -> u64 {
        let listed = self.pricing.as_ref().map_or(0, |model| model.context_window);
        if listed > 0 {
            return listed;
        }
        let latest = session.entries.iter().rev().find_map(|entry| match entry {
            Entry::Reply(reply) if !reply.model.is_empty() => Some(reply.model.as_str()),
            _ => None,
        });
        if latest == Some(self.model.as_str()) { session.window } else { 0 }
    }

    /// Runs the calls of one reply and reports each one's result, in the
    /// order they were made. Calls that only look and follow one another
    /// run side by side, as nothing they do can change what another sees,
    /// and so do subagents started one after another; any other call runs
    /// alone, after those before it. In a subagent (`nested`), the engine's
    /// own tools are refused. What a call costs beside tokens is added to
    /// `owed`.
    #[expect(clippy::too_many_arguments, reason = "the loop's state, passed on as it is")]
    fn run_calls(
        &self,
        calls: &[ToolCall],
        specs: &[ToolSpec<'_>],
        remote: &[McpTool],
        inbox: &Inbox,
        session: &mut Session,
        emit: &mut dyn FnMut(&mut Session, AgentEvent),
        (nested, owed): (bool, &mut f64),
    ) {
        let cancel: &AtomicBool = &inbox.cancel;
        let ours = |call: &ToolCall| !remote.iter().any(|tool| tool.name == call.name);
        let mut rest = calls;
        while let Some((call, after)) = rest.split_first() {
            if call.name == AGENT && ours(call) && !nested && !inbox.stopped() {
                let starting: Vec<&ToolCall> =
                    rest.iter().take(SUBAGENTS).take_while(|call| call.name == AGENT && ours(call)).collect();
                self.run_agents(&starting, specs, remote, inbox, session, emit);
                rest = rest.get(starting.len()..).unwrap_or_default();
                continue;
            }
            let looking: Vec<(&ToolCall, Value)> = rest
                .iter()
                .take(SIDE_BY_SIDE)
                .map_while(|call| self.looks(call, remote).map(|input| (call, input)))
                .collect();
            if looking.len() < 2 || inbox.stopped() {
                let result = self.execute(call, remote, inbox, session, emit, (nested, owed));
                self.report(call, result, session, emit);
                rest = after;
                continue;
            }
            let outputs: Vec<Result<String, String>> = std::thread::scope(|scope| {
                let running: Vec<_> = looking
                    .iter()
                    .map(|(call, input)| scope.spawn(|| tools::run(&call.name, input, &self.workspace, cancel)))
                    .collect();
                running
                    .into_iter()
                    .map(|run| run.join().unwrap_or_else(|_| Err("The tool stopped unexpectedly.".to_owned())))
                    .collect()
            });
            for ((call, _), result) in looking.iter().zip(outputs) {
                self.report(call, result, session, emit);
            }
            rest = rest.get(looking.len()..).unwrap_or_default();
        }
    }

    /// Reports what `call` came to: the picture a `read` showed, when it
    /// showed one, then its result.
    fn report(
        &self,
        call: &ToolCall,
        result: Result<String, String>,
        session: &mut Session,
        emit: &mut dyn FnMut(&mut Session, AgentEvent),
    ) {
        if result.is_ok() && call.name == "read" && !session.blind {
            let input = serde_json::from_str::<Value>(&call.arguments).unwrap_or(Value::Null);
            if let Some(picture) = tools::picture(&input, &self.workspace) {
                emit(session, AgentEvent::ToolPicture { id: call.call_id.clone(), picture });
                let output = format!("{} It is shown to you with this result.", result.unwrap_or_default());
                emit(session, AgentEvent::ToolResult { id: call.call_id.clone(), output, is_error: false });
                return;
            }
        }
        let (output, is_error) = match result {
            Ok(output) => (output, false),
            Err(output) => (output, true),
        };
        emit(session, AgentEvent::ToolResult { id: call.call_id.clone(), output, is_error });
    }

    /// Runs the subagents `starting` asks for, side by side, passing on what
    /// each says and does as it happens, and reports each one's answer as
    /// its call's result.
    fn run_agents(
        &self,
        starting: &[&ToolCall],
        specs: &[ToolSpec<'_>],
        remote: &[McpTool],
        inbox: &Inbox,
        session: &mut Session,
        emit: &mut dyn FnMut(&mut Session, AgentEvent),
    ) {
        let key = session.id.clone();
        let (events, heard) = mpsc::channel::<AgentEvent>();
        let answers: Vec<Result<String, String>> = std::thread::scope(|scope| {
            let running: Vec<_> = starting
                .iter()
                .map(|call| {
                    let events = events.clone();
                    let key = key.as_str();
                    scope.spawn(move || self.subagent(call, specs, remote, inbox, &events, key))
                })
                .collect();
            // Every subagent holds a sender until it is done: the last one ends this.
            drop(events);
            for event in heard {
                emit(session, event);
            }
            running
                .into_iter()
                .map(|run| run.join().unwrap_or_else(|_| Err("The subagent stopped unexpectedly.".to_owned())))
                .collect()
        });
        for (call, answer) in starting.iter().zip(answers) {
            let (output, is_error) = match answer {
                Ok(output) => (output, false),
                Err(output) => (output, true),
            };
            let ended = if inbox.stopped() {
                "Stopped"
            } else if is_error {
                "Failed"
            } else {
                "Done"
            };
            emit(session, AgentEvent::Activity { id: call.call_id.clone(), text: ended.to_owned() });
            emit(session, AgentEvent::ToolResult { id: call.call_id.clone(), output: bounded(&output), is_error });
        }
    }

    /// One subagent's work on the brief `call` gave it, in a conversation
    /// of its own that shares the turn's system prompt and tools (and so
    /// the provider's cache of them). What it says and does goes out on
    /// `events`, as part of `call`; its answer is what its last reply said.
    fn subagent(
        &self,
        call: &ToolCall,
        specs: &[ToolSpec<'_>],
        remote: &[McpTool],
        inbox: &Inbox,
        events: &mpsc::Sender<AgentEvent>,
        key: &str,
    ) -> Result<String, String> {
        let input = serde_json::from_str::<Value>(&call.arguments).unwrap_or(Value::Null);
        let brief = input.get("prompt").and_then(Value::as_str).filter(|brief| !brief.trim().is_empty());
        let brief = brief.ok_or_else(|| "missing `prompt`: the subagent's brief".to_owned())?;
        let mut sub = Session::new("subagent");
        // The turn's own key: its requests are kept on the machines that cache the shared prefix.
        key.clone_into(&mut sub.id);
        sub.prompt(brief, SUBAGENT_NOTE);
        let parent = call.call_id.clone();
        let mut emit = |sub: &mut Session, event: AgentEvent| {
            sub.apply(&event);
            let passed = match event {
                AgentEvent::ToolCall(ref inner) => {
                    let summary = tools::summary(&serde_json::from_str(&inner.input).unwrap_or(Value::Null));
                    let doing =
                        if summary.is_empty() { inner.name.clone() } else { format!("{} {summary}", inner.name) };
                    let _ = events.send(AgentEvent::Activity { id: parent.clone(), text: doing });
                    Some(AgentEvent::Sub { parent: parent.clone(), event: Box::new(event) })
                }
                // Its usage is logged apart (it is no reply of the session's).
                AgentEvent::Text(_) | AgentEvent::Thinking(_) | AgentEvent::ReplyEnded { .. } => {
                    Some(AgentEvent::Sub { parent: parent.clone(), event: Box::new(event) })
                }
                AgentEvent::ToolResult { .. }
                | AgentEvent::ToolPicture { .. }
                | AgentEvent::Aside { .. }
                | AgentEvent::Permission(_)
                | AgentEvent::PermissionGone(_) => Some(event),
                AgentEvent::Status(text) if !text.is_empty() => Some(AgentEvent::Activity { id: parent.clone(), text }),
                _ => None,
            };
            if let Some(event) = passed {
                let _ = events.send(event);
            }
        };
        self.work(&mut sub, specs, remote, inbox, &mut emit, None)?;
        if inbox.stopped() {
            return Err("Stopped by the user.".to_owned());
        }
        let answer = sub
            .entries
            .iter()
            .rev()
            .find_map(|entry| match entry {
                Entry::Reply(reply) => Some(
                    reply
                        .blocks
                        .iter()
                        .filter_map(|block| if let Block::Text { text } = block { Some(text.as_str()) } else { None })
                        .collect::<String>(),
                ),
                _ => None,
            })
            .unwrap_or_default();
        if answer.trim().is_empty() {
            return Err("The subagent ended without an answer.".to_owned());
        }
        Ok(answer)
    }

    /// The arguments of `call` when it only looks and needs no asking (a
    /// `read`, `list` or `search` of what the agent may see): such a call
    /// can run beside others.
    fn looks(&self, call: &ToolCall, remote: &[McpTool]) -> Option<Value> {
        let own = matches!(call.name.as_str(), "read" | "list" | "search")
            && !remote.iter().any(|tool| tool.name == call.name);
        let input = serde_json::from_str::<Value>(&call.arguments).ok().filter(|input| own && input.is_object())?;
        (tools::risk(&call.name, &input, &self.workspace) == Risk::Safe).then_some(input)
    }

    /// Takes the user's follow-ups into the conversation, after what is
    /// there, unless the turn was stopped (the app then sends them again).
    /// Returns whether there were any.
    fn take_follow_ups(session: &mut Session, inbox: &Inbox, emit: &mut dyn FnMut(&mut Session, AgentEvent)) -> bool {
        if inbox.stopped() {
            return false;
        }
        let taken = inbox.take_follow_ups();
        for message in &taken {
            let note = if message.note().is_empty() { FOLLOW_UP } else { message.note() }.to_owned();
            let FollowUp { id, text, files, by } = message.clone();
            emit(session, AgentEvent::FollowUp { id, text, note, files, by });
        }
        !taken.is_empty()
    }

    /// One streamed response, asked for again while that may help: a request
    /// that failed, as often as [`RETRIES`] has waits, and a reply that broke
    /// off [`BROKEN`] times of those ([`may_retry`]; `nested`: a subagent's).
    /// `Ok(None)` when the turn was stopped.
    fn respond(
        &self,
        session: &mut Session,
        specs: &[ToolSpec<'_>],
        inbox: &Inbox,
        emit: &mut dyn FnMut(&mut Session, AgentEvent),
        nested: bool,
    ) -> Result<Option<Completion>, Error> {
        let wire = self.client.wire(&self.model);
        let key = session.id.clone();
        let (mut failures, mut broken) = (0, 0);
        let (mut forgot, mut blinded) = (false, false);
        loop {
            let input = history(&session.entries, Some((wire, &self.model)), self.blind(session));
            let mut request = self.request(&input, specs, &key);
            if session.unthinking {
                request.reasoning = Some(crate::deepseek::OFF);
            }
            emit(session, AgentEvent::ReplyStarted);
            let (mut completion, mut written, mut server_tools) = (None, false, 0u32);
            let result = self.client.stream_response(&request, &inbox.cancel, |event| match event {
                StreamEvent::Text(text) => {
                    written = true;
                    emit(session, AgentEvent::Text(text));
                }
                StreamEvent::Reasoning(text) => {
                    written = true;
                    emit(session, AgentEvent::Thinking(text));
                }
                StreamEvent::ServerTool { name, input } => {
                    written = true;
                    server_tools += 1;
                    // Not one of ours to answer: shown as done.
                    let id = format!("{SERVER_CALL}{server_tools}-{}", crate::session::new_id());
                    emit(session, AgentEvent::ToolCall(ToolUse { id: id.clone(), name, input, ..ToolUse::default() }));
                    emit(
                        session,
                        AgentEvent::ToolResult {
                            id,
                            output: "Done on Anthropic's servers.".to_owned(),
                            is_error: false,
                        },
                    );
                }
                StreamEvent::Completed(done) => completion = Some(done),
            });
            let error = match (result, completion) {
                (Ok(true), Some(completion)) => return Ok(Some(completion)),
                (Ok(_), _) if inbox.stopped() => {
                    emit(session, ended("Stopped."));
                    return Ok(None);
                }
                (Ok(_), _) => Error::Response {
                    code: None,
                    message: "The connection closed before the reply was complete.".to_owned(),
                },
                (Err(e), _) => e,
            };
            // The reply it started is taken back whenever it is asked for again: in the engine's
            // conversation and in the app's, which is told.
            //
            // Anthropic refuses reasoning kept under a conversation that
            // changed since (a reply saved before the prompt was kept): from
            // here on those replies go back as plain text and calls.
            if wire == Wire::Messages && !written && !forgot && refuses_replay(&error) && replays_kept(session) {
                forgot = true;
                emit(session, AgentEvent::TakenBack);
                emit(session, AgentEvent::ForgetReplays);
                continue;
            }
            // A model that cannot look at pictures is shown none from now on.
            let pictured = shows_pictures(session) || (!session.blind && attaches_pictures(session));
            if !written && !blinded && refuses_pictures(&error) && pictured {
                blinded = true;
                emit(session, AgentEvent::TakenBack);
                emit(session, AgentEvent::Blind);
                continue;
            }
            // DeepSeek wants the reasoning of every reply back while it thinks. Should it refuse what
            // went back all the same, the conversation goes on without thinking, which asks for none.
            let thinking = crate::deepseek::thinks(request.reasoning);
            if self.client.deepseek && !written && thinking && crate::deepseek::refuses_reasoning(&error) {
                emit(session, AgentEvent::TakenBack);
                emit(session, AgentEvent::Unthinking);
                if !nested {
                    emit(session, AgentEvent::Note(crate::deepseek::UNTHINKING.to_owned()));
                }
                continue;
            }
            // A full context is the caller's to deal with, by summarising.
            if error.is_context_overflow() && !written {
                emit(session, AgentEvent::TakenBack);
                return Err(error);
            }
            // A reply that broke off (the connection closed on it, or its last line came in half)
            // is asked for again like a request that failed, but not as often.
            let half = matches!(error, Error::Decode(_));
            let broke = written || half;
            let may = may_retry((written, half), nested, broken);
            let wait = RETRIES.get(failures).copied().filter(|_| may && (half || error.is_retryable()));
            let Some(wait) = wait else {
                emit(session, ended(&self.tell(&error)));
                return Err(error);
            };
            failures += 1;
            broken += usize::from(broke);
            let wait = error.retry_after().unwrap_or(wait);
            emit(session, AgentEvent::TakenBack);
            emit(session, AgentEvent::Status(format!("{error}. Trying again in {}s…", wait.as_secs().max(1))));
            if !inbox.pause(wait) {
                return Ok(None);
            }
            emit(session, AgentEvent::Status(String::new()));
        }
    }

    /// Decides whether `call` may run, asks if it must, and runs it: one
    /// of the app's own tools, one of the engine's, the provider's web
    /// search, or one of an MCP server's (`remote`). `Err` is the failure or
    /// refusal the model reads. What it costs beside tokens is added to
    /// `owed`.
    fn execute(
        &self,
        call: &ToolCall,
        remote: &[McpTool],
        inbox: &Inbox,
        session: &mut Session,
        emit: &mut dyn FnMut(&mut Session, AgentEvent),
        (nested, owed): (bool, &mut f64),
    ) -> Result<String, String> {
        if inbox.stopped() {
            return Err("Stopped by the user before it ran.".to_owned());
        }
        // Eager streaming does not check the JSON for us.
        let Some(input) = serde_json::from_str::<Value>(&call.arguments).ok().filter(Value::is_object) else {
            return Err("INVALID_JSON: the arguments were not a JSON object. Send the call again.".to_owned());
        };
        // What a server's tool does is the server's business: it is treated as anything that needs asking.
        let theirs = remote.iter().find(|tool| tool.name == call.name);
        if theirs.is_none() && matches!(call.name.as_str(), TODO | ASK | AGENT) {
            if nested {
                return Err(format!("A subagent has no `{}` tool: do the work and answer.", call.name));
            }
            return match call.name.as_str() {
                TODO => todo(&input),
                ASK => Self::question(call, &input, inbox, session, emit),
                _ => Err("The subagent could not be started.".to_owned()),
            };
        }
        if theirs.is_none() && lead::tool(&call.name).is_some() {
            if nested {
                return Err("Only the lead itself has the tools for its sessions: do the work and answer.".to_owned());
            }
            if session.lead.is_some() {
                return Self::host(call, inbox, session, emit);
            }
        }
        let risk = if theirs.is_some() { Risk::Ask } else { tools::risk(&call.name, &input, &self.workspace) };
        let approved = || self.approved.lock().is_ok_and(|approved| approved.contains(&call.name));
        let allowed = match (risk, self.autonomy) {
            (Risk::Forbidden, _) => return Err("Refused: AtroxaBot's own data folder is off limits.".to_owned()),
            (Risk::Safe, _) | (_, Autonomy::Full) | (Risk::Edit, Autonomy::Edits | Autonomy::Auto) => true,
            (_, Autonomy::ReadOnly) => {
                return Err("Refused: this agent is read-only. Tell the user what you would have done.".to_owned());
            }
            _ => approved(),
        };
        if !allowed {
            self.ask(call, &input, inbox, session, emit)?;
        }
        match (theirs, &self.mcp) {
            (Some(tool), Some(hub)) => hub.call(tool, &input, &inbox.cancel),
            _ if call.name == crate::deepseek::SEARCH && self.client.searches() => self.search(&input, inbox, owed),
            _ => tools::run(&call.name, &input, &self.workspace, &inbox.cancel),
        }
    }

    /// Searches the web for the model, with the search engine of the
    /// session's own provider, and returns the pages found for it to read.
    /// One that was too busy to answer is asked again after a moment
    /// ([`SEARCH_WAITS`]); one that found something adds its price to
    /// `owed`. `Err` is the failure the model reads.
    fn search(&self, input: &Value, inbox: &Inbox, owed: &mut f64) -> Result<String, String> {
        let body = crate::deepseek::search_body(input)?;
        let mut waits = SEARCH_WAITS.iter();
        loop {
            let error = match self.client.search(&body) {
                Ok((pages, found)) => {
                    if found > 0 {
                        *owed += crate::deepseek::SEARCH_PRICE;
                    }
                    return Ok(pages);
                }
                Err(error) => error,
            };
            let Some(wait) = waits.next().filter(|_| error.is_retryable()) else {
                return Err(format!("The search failed: {}", self.tell(&error)));
            };
            if !inbox.pause(*wait) {
                return Err("Stopped by the user before it ran.".to_owned());
            }
        }
    }

    /// Has the app do what a lead's `call` of one of its tools asks, and returns what it says.
    fn host(
        call: &ToolCall,
        inbox: &Inbox,
        session: &mut Session,
        emit: &mut dyn FnMut(&mut Session, AgentEvent),
    ) -> Result<String, String> {
        let (id, name, input) = (call.call_id.clone(), call.name.clone(), call.arguments.clone());
        emit(session, AgentEvent::Host { id, name, input });
        match inbox.verdict(&call.call_id) {
            Some(Verdict::Answer(said)) => Ok(said),
            Some(Verdict::Deny(why) | Verdict::Refuse(why)) => Err(why),
            Some(Verdict::Allow | Verdict::AllowAlways) => Ok("Done.".to_owned()),
            None => Err("Stopped by the user before it was done.".to_owned()),
        }
    }

    /// Asks the user the questions of an `ask` call, on the card the app
    /// shows for them, and returns their answers. `Err` when they dismissed
    /// it or the turn was stopped.
    fn question(
        call: &ToolCall,
        input: &Value,
        inbox: &Inbox,
        session: &mut Session,
        emit: &mut dyn FnMut(&mut Session, AgentEvent),
    ) -> Result<String, String> {
        let asked = questions(input)?;
        let ask = Ask {
            id: call.call_id.clone(),
            tool: QUESTION_TOOL.to_owned(),
            input: call.arguments.clone(),
            summary: asked.first().cloned().unwrap_or_default(),
            ..Ask::default()
        };
        emit(session, AgentEvent::Permission(ask));
        let verdict = inbox.verdict(&call.call_id);
        emit(session, AgentEvent::PermissionGone(call.call_id.clone()));
        match verdict {
            Some(Verdict::Answer(updated)) => Ok(answers(&asked, &updated)),
            Some(Verdict::Deny(why) | Verdict::Refuse(why)) if !why.trim().is_empty() => Err(why.trim().to_owned()),
            Some(Verdict::Deny(_) | Verdict::Refuse(_) | Verdict::Allow | Verdict::AllowAlways) => {
                Err(DISMISSED.to_owned())
            }
            None => Err("Stopped by the user before they answered.".to_owned()),
        }
    }

    /// Asks the user whether `call` may run and waits for the answer.
    /// `Err` is the refusal the model reads.
    fn ask(
        &self,
        call: &ToolCall,
        input: &Value,
        inbox: &Inbox,
        session: &mut Session,
        emit: &mut dyn FnMut(&mut Session, AgentEvent),
    ) -> Result<(), String> {
        let ask = Ask {
            id: call.call_id.clone(),
            tool: call.name.clone(),
            input: call.arguments.clone(),
            summary: tools::summary(input),
            call: call.call_id.clone(),
            always: true,
            // Every call of the tool from here on, not this one alone.
            scope: call.name.clone(),
            ..Ask::default()
        };
        emit(session, AgentEvent::Permission(ask));
        let verdict = inbox.verdict(&call.call_id);
        emit(session, AgentEvent::PermissionGone(call.call_id.clone()));
        match verdict {
            Some(Verdict::Allow | Verdict::Answer(_)) => Ok(()),
            Some(Verdict::AllowAlways) => {
                if let Ok(mut approved) = self.approved.lock() {
                    approved.insert(call.name.clone());
                }
                Ok(())
            }
            Some(Verdict::Deny(why)) if why.trim().is_empty() => Err("The user declined this.".to_owned()),
            Some(Verdict::Deny(why)) => Err(format!("The user declined this: {}", why.trim())),
            Some(Verdict::Refuse(why)) => Err(why),
            None => Err("Stopped by the user before it ran.".to_owned()),
        }
    }

    /// Asks the model for a summary and continues from it: of everything
    /// before the latest prompt when the turn has only just begun, and of
    /// everything, the turn's own work included, once it is under way
    /// (what fills a context mid-turn is that work).
    ///
    /// A conversation that still `fits` is asked about the way the turn's
    /// own requests are (the same tools `specs`, its replies as they
    /// arrived, the same effort and cache key), so that the provider reads
    /// it from its cache and only the summary is paid in full. One that
    /// outgrew the context, or whose model answered that with anything but
    /// a summary, is asked about in plain words: its replies as text and
    /// calls, no pictures, no tools, which is the least it can be.
    fn compact(
        &self,
        session: &mut Session,
        specs: &[ToolSpec<'_>],
        inbox: &Inbox,
        emit: &mut dyn FnMut(&mut Session, AgentEvent),
        fits: bool,
    ) -> Result<(), String> {
        let end = session.summary_end();
        if end == 0 {
            return Err("This prompt alone does not fit the model's context.".to_owned());
        }
        emit(session, AgentEvent::Status("Summarising the conversation to make room…".to_owned()));
        let (wire, key) = (self.client.wire(&self.model), session.id.clone());
        let (mut summary, mut failure) = (String::new(), None);
        for cached in [true, false] {
            if (cached && !fits) || inbox.stopped() {
                continue;
            }
            let earlier = session.entries.get(..end).unwrap_or_default();
            let mut input = history(earlier, cached.then_some((wire, self.model.as_str())), self.blind(session));
            if !cached {
                // The words are what is summarised; pictures would only cost.
                input.retain(|item| !matches!(item, InputItem::Image { .. }));
                for item in &mut input {
                    if let InputItem::ToolOutput { picture, .. } = item {
                        *picture = None;
                    }
                }
            }
            input.push(InputItem::text(Role::User, SUMMARY_PROMPT));
            let request = if cached {
                // As the turn asks, also where it asks without thinking.
                let reasoning = if session.unthinking { Some(crate::deepseek::OFF) } else { self.effort.as_deref() };
                ResponseRequest { reasoning, ..self.request(&input, specs, &key) }
            } else {
                ResponseRequest {
                    reasoning: None,
                    tools: &[],
                    web: false,
                    cache_key: None,
                    ..self.request(&input, &[], &key)
                }
            };
            let (mut written, mut done) = (String::new(), None);
            let result = self.client.stream_response(&request, &inbox.cancel, |event| match event {
                StreamEvent::Text(text) => written.push_str(&text),
                StreamEvent::Completed(completion) => done = Some(completion),
                StreamEvent::Reasoning(_) | StreamEvent::ServerTool { .. } => {}
            });
            // It is no reply of the conversation: what it used is counted apart.
            if let Some(usage) = done.as_ref().map(|done| done.usage).filter(|usage| !usage.is_empty()) {
                emit(session, AgentEvent::Aside { model: self.model.clone(), usage, cost: self.cost(usage) });
            }
            // A model that reached for its tools was not summarising.
            let called = done.is_some_and(|done| !done.tool_calls.is_empty());
            match result {
                Ok(true) if !called && !written.trim().is_empty() => {
                    summary = written;
                    break;
                }
                Ok(_) => failure = None,
                Err(error) => failure = Some(error),
            }
        }
        emit(session, AgentEvent::Status(String::new()));
        if !summary.is_empty() {
            emit(session, AgentEvent::Summarized(summary.trim().to_owned()));
            return Ok(());
        }
        if inbox.stopped() {
            return Err("Stopped.".to_owned());
        }
        Err(match failure {
            None => "The conversation is too long for this model, and it could not be summarised.".to_owned(),
            Some(e) => format!("The conversation is too long for this model, and summarising it failed: {e}"),
        })
    }

    /// `/compact`: summarises the conversation now, so the next turn starts
    /// from the summary. Always ends with [`AgentEvent::TurnEnded`].
    pub fn compact_now(&self, session: &mut Session, inbox: &Inbox, emit: &mut dyn FnMut(AgentEvent)) {
        let mut emit = |session: &mut Session, event: AgentEvent| {
            session.apply(&event);
            emit(event);
        };
        // The latest prompt is answered: everything so far is summarised.
        let problem = if session.working() {
            let offered = self.offered(session, &mut emit);
            self.compact(session, &offered.specs(), inbox, &mut emit, true).err()
        } else {
            Some("There is nothing to summarise yet.".to_owned())
        };
        if problem.is_none() {
            emit(session, AgentEvent::Note("Conversation summarised".to_owned()));
        }
        emit(session, AgentEvent::Status(String::new()));
        emit(session, AgentEvent::TurnEnded { problem });
    }
}

/// What an `ask` call asks: its questions' words. `Err` says what is wrong
/// with a call that asks nothing a card can show.
fn questions(input: &Value) -> Result<Vec<String>, String> {
    let listed = input.get("questions").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let asked: Vec<String> = listed
        .iter()
        .filter_map(|question| question.get("question").and_then(Value::as_str))
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
        .collect();
    if asked.is_empty() {
        return Err("`questions` must hold at least one question, each with its `question` and `options`.".to_owned());
    }
    if asked.len() > 4 {
        return Err("Ask at most four questions at a time.".to_owned());
    }
    Ok(asked)
}

/// The user's answers, as the model reads them: the card files each under
/// its question in the call's new input (`answers`).
fn answers(asked: &[String], updated: &str) -> String {
    let updated = serde_json::from_str::<Value>(updated).unwrap_or(Value::Null);
    let given = updated.get("answers");
    let mut out = String::from("The user answered:\n");
    for question in asked {
        let answer = given.and_then(|given| given.get(question)).map_or_else(String::new, |answer| match answer {
            Value::String(text) => text.trim().to_owned(),
            Value::Array(picked) => picked.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
            other => other.to_string(),
        });
        let answer = if answer.is_empty() { "(no answer)".to_owned() } else { answer };
        let _ = write!(out, "\n- {question} {answer}");
    }
    out
}

/// Takes the agent's task list (a `todo` call): what it says back. The
/// list itself is read from the call by [`Session::todos`].
fn todo(input: &Value) -> Result<String, String> {
    let listed = input.get("todos").and_then(Value::as_array).ok_or("missing `todos`: the whole list")?;
    let (mut done, mut active, mut waiting) = (0, 0, 0);
    for (number, task) in (1..).zip(listed) {
        let field = |key: &str| task.get(key).and_then(Value::as_str).map(str::trim).unwrap_or_default();
        if field("content").is_empty() {
            return Err(format!("task {number} has no `content`"));
        }
        match field("status") {
            "completed" => done += 1,
            "in_progress" => active += 1,
            "pending" => waiting += 1,
            other => {
                return Err(format!(
                    "task {number} has the status `{other}`; it must be `pending`, `in_progress` or `completed`"
                ));
            }
        }
    }
    let mut out = format!("Task list saved: {done} done, {active} in progress, {waiting} to do.");
    if active > 1 {
        out.push_str(" Keep one task in progress at a time.");
    }
    Ok(out)
}

/// `output` cut to what one tool result may hold, keeping its start and end.
fn bounded(output: &str) -> String {
    const MOST: usize = 30_000;
    if output.chars().count() <= MOST {
        return output.to_owned();
    }
    let head: String = output.chars().take(MOST / 2).collect();
    let tail: String = output.chars().rev().take(MOST / 2).collect::<Vec<_>>().into_iter().rev().collect();
    format!("{head}\n\n[… the middle was left out …]\n\n{tail}")
}

/// `text` as a line in a list or under a card: its first line that says
/// something, trimmed, with an ellipsis when more follows. A command run
/// in the background may be a whole script, which is no line.
pub(crate) fn headline(text: &str) -> String {
    let text = text.trim();
    let Some((first, rest)) = text.split_once('\n') else { return text.to_owned() };
    let first = first.trim_end();
    if rest.trim().is_empty() { first.to_owned() } else { format!("{first} …") }
}

/// Whether Anthropic refused a request for the reasoning it replays: kept
/// under a conversation that is not as it was when it was written.
fn refuses_replay(error: &Error) -> bool {
    let Error::Api { status: 400, message, .. } = error else { return false };
    let message = message.to_ascii_lowercase();
    message.contains("thinking")
        && ["binding", "prefix", "mismatch", "cannot be modified", "modified"].iter().any(|word| message.contains(word))
}

/// Whether a provider refused a request for the pictures in it: the model
/// takes none (DeepSeek's "unknown variant `image_url`", OpenAI's "only
/// supported by certain models", "does not support images").
fn refuses_pictures(error: &Error) -> bool {
    let (Error::Api { status: 400 | 404 | 415 | 422, message, .. } | Error::Response { message, .. }) = error else {
        return false;
    };
    let message = message.to_ascii_lowercase();
    (message.contains("image") || message.contains("vision") || message.contains("multimodal"))
        && ["support", "unknown variant", "not allowed", "invalid content", "must be a string", "only"]
            .iter()
            .any(|words| message.contains(words))
}

/// Whether a reply that failed may be asked for again, `broken` ones before
/// it in this request: always while it had not begun, and one that broke
/// off (it had `written` something, or its last line came in `half`)
/// [`BROKEN`] times at most. What a subagent (`nested`) wrote is part of
/// its call by then and cannot be taken back: that one is not asked again.
fn may_retry((written, half): (bool, bool), nested: bool, broken: usize) -> bool {
    if !written && !half {
        return true;
    }
    broken < BROKEN && !(nested && written)
}

/// Whether the reply `session` ends with says and does nothing: no words
/// and no call, whatever it thought.
fn says_nothing(session: &Session) -> bool {
    let Some(Entry::Reply(reply)) = session.entries.last() else { return false };
    reply.blocks.iter().all(|block| match block {
        Block::Text { text } => text.trim().is_empty(),
        Block::Thinking { .. } => true,
        Block::Tool(_) => false,
    })
}

/// Whether a picture a result showed goes with `session`'s next request.
fn shows_pictures(session: &Session) -> bool {
    session.entries.iter().any(|entry| matches!(entry, Entry::Reply(reply) if shown(&reply.blocks)))
}

/// Whether the user sent `session` a picture, which goes with its requests
/// to a model that takes them.
fn attaches_pictures(session: &Session) -> bool {
    session.entries.iter().any(|entry| matches!(entry, Entry::User { files, .. } if pictured(files)))
}

/// Whether one of `files` is a picture, by its name.
fn pictured(files: &[String]) -> bool {
    files.iter().any(|file| attach::media_type(file).is_some())
}

/// Whether a result among `blocks`, a subagent's included, showed a picture.
fn shown(blocks: &[Block]) -> bool {
    blocks.iter().any(|block| matches!(block, Block::Tool(call) if call.picture.is_some() || shown(&call.sub)))
}

/// How long Anthropic's API keeps a prompt cached after a request used it, in seconds (the cache this
/// engine asks for, see `messages.rs`).
const API_CACHE_KEPT: u64 = 5 * 60;

/// Whether any of `session`'s replies goes back to Anthropic as it arrived.
fn replays_kept(session: &Session) -> bool {
    session
        .entries
        .iter()
        .any(|entry| matches!(entry, Entry::Reply(reply) if reply.wire == Wire::Messages && !reply.raw.is_empty()))
}

/// The event closing a reply that failed with `problem`.
fn ended(problem: &str) -> AgentEvent {
    AgentEvent::ReplyEnded {
        raw: Vec::new(),
        wire: Wire::default(),
        model: String::new(),
        usage: Usage::default(),
        cost: 0.0,
        problem: problem.to_owned(),
    }
}

/// How many characters `specs` take as the model is sent them.
fn spec_size(specs: &[ToolSpec<'_>]) -> usize {
    specs
        .iter()
        .map(|spec| spec.name.len() + spec.description.chars().count() + spec.parameters.to_string().len())
        .sum()
}

/// What a context of `total` tokens (as the provider counted them) holds,
/// by kind: each of the `fixed` parts (a name and its size in characters)
/// at about four characters a token, and the conversation the rest. Parts
/// that take nothing are left out; empty while nothing was counted.
fn context_parts(fixed: &[(&str, usize)], total: u64) -> Vec<ContextPart> {
    if total == 0 {
        return Vec::new();
    }
    let estimated: Vec<u64> = fixed.iter().map(|(_, size)| (*size as u64).div_ceil(4)).collect();
    let sum: u64 = estimated.iter().sum();
    // The estimates are rough: they never take more than the provider counted.
    let scale = if sum > total { total as f64 / sum as f64 } else { 1.0 };
    let mut parts: Vec<ContextPart> = fixed
        .iter()
        .zip(estimated)
        .map(|((name, _), tokens)| ContextPart::new(*name, (tokens as f64 * scale) as u64))
        .collect();
    let held: u64 = parts.iter().map(|part| part.tokens).sum();
    parts.push(ContextPart::new("Messages", total.saturating_sub(held)));
    parts.retain(|part| part.tokens > 0);
    parts
}

/// The request input for `entries`, from the latest summary on. A reply
/// goes back as it arrived when the wire and model it is `sent_to` can
/// take it (see [`replays`]), else as it was made: what it said, then its
/// calls together, then their results (and before them, over Chat
/// Completions, what it thought, for the provider that wants that back);
/// `None` sends every reply as text and calls. Every call is answered, as
/// every API requires, and a call's picture goes with its result. A reply
/// that was cut off at the output limit is followed by a line that says so.
/// A model that takes no pictures (`blind`) gets those the user attached
/// as it gets any other file, by their paths, and is told why.
fn history(entries: &[Entry], sent_to: Option<(Wire, &str)>, blind: bool) -> Vec<InputItem> {
    let thoughts = matches!(sent_to, Some((Wire::Chat, _)));
    let start = entries.iter().rposition(|e| matches!(e, Entry::Summary { .. })).unwrap_or(0);
    let entries = entries.get(start..).unwrap_or_default();
    let mut input = Vec::new();
    for (at, entry) in entries.iter().enumerate() {
        match entry {
            Entry::Summary { text } => {
                let mut said = format!("Summary of the conversation so far:\n\n{text}");
                // Summarised mid-turn: nothing follows yet, and the work goes on.
                if at + 1 == entries.len() {
                    said.push_str(CARRY_ON);
                }
                input.push(InputItem::text(Role::User, said));
            }
            Entry::User { text, note, files, .. } => {
                // Pictures first, then the words (and the paths of whatever is no picture).
                let (images, named) =
                    if blind { (Vec::new(), files.iter().map(String::as_str).collect()) } else { attach::split(files) };
                input.extend(
                    images.into_iter().map(|image| InputItem::Image { media_type: image.media_type, data: image.data }),
                );
                let mut text = attach::with_paths(text, &named);
                if blind && pictured(files) {
                    text.push_str(NAMED_ONLY);
                }
                input.push(InputItem::text(
                    Role::User,
                    if note.is_empty() { text } else { format!("{note}\n\n{text}") },
                ));
            }
            Entry::Note { .. } => {}
            Entry::Reply(reply) => {
                let replayed = sent_to.is_some_and(|(wire, model)| replays(reply, wire, model));
                if replayed {
                    input.push(InputItem::Replay(reply.raw.clone()));
                }
                let (mut said, mut thought) = (String::new(), String::new());
                let (mut calls, mut outputs) = (Vec::new(), Vec::new());
                for block in &reply.blocks {
                    match block {
                        Block::Text { text } => said.push_str(text),
                        Block::Thinking { text } => {
                            if thoughts && !replayed {
                                thought.push_str(text);
                            }
                        }
                        Block::Tool(call) => {
                            // Among replayed blocks, only our own calls await an answer;
                            // Anthropic's server tools mean nothing anywhere else.
                            if replayed && !holds_call(reply, &call.id) {
                                continue;
                            }
                            if !replayed && call.id.starts_with(SERVER_CALL) {
                                continue;
                            }
                            if !replayed {
                                let call = ToolCall {
                                    call_id: call.id.clone(),
                                    name: call.name.clone(),
                                    arguments: call.input.clone(),
                                };
                                calls.push(InputItem::ToolCall(call));
                            }
                            outputs.push(InputItem::ToolOutput {
                                call_id: call.id.clone(),
                                output: call.output.clone().unwrap_or_else(|| INTERRUPTED.to_owned()),
                                is_error: call.is_error || call.output.is_none(),
                                picture: call.picture.clone(),
                            });
                        }
                    }
                }
                let said = Some(said).filter(|said| !replayed && !said.trim().is_empty());
                // A thought goes with the reply it led to: one that said and did nothing has none.
                if !thought.trim().is_empty() && (said.is_some() || !calls.is_empty()) {
                    input.push(InputItem::Thought(thought));
                }
                input.extend(said.map(|said| InputItem::text(Role::Assistant, said)));
                input.extend(calls);
                input.extend(outputs);
                if reply.problem == CUT_OFF {
                    input.push(InputItem::text(Role::User, CUT_OFF_NOTE));
                }
            }
        }
    }
    input
}

/// Whether `reply` goes back as it arrived to `model` over `wire`: only
/// over the wire it came by, and (but for Claude, whose API leaves out
/// what a model cannot read) only to the model that wrote it, whose own
/// reasoning it carries.
fn replays(reply: &Reply, wire: Wire, model: &str) -> bool {
    !reply.raw.is_empty() && reply.wire == wire && (wire == Wire::Messages || reply.model == model)
}

/// Whether the call `id` is one of those `reply` holds as it arrived.
fn holds_call(reply: &Reply, id: &str) -> bool {
    match reply.wire {
        Wire::Messages => reply.raw.iter().any(|block| block["type"] == "tool_use" && block["id"] == id),
        Wire::Chat => reply
            .raw
            .first()
            .and_then(|message| message["tool_calls"].as_array())
            .is_some_and(|calls| calls.iter().any(|call| call["id"] == id)),
        Wire::Responses => reply.raw.iter().any(|item| item["type"] == "function_call" && item["call_id"] == id),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_context_is_told_apart_by_kind() {
        let fixed = [("System prompt", 4_000), ("System tools", 8_000), ("MCP tools", 0), ("Memory files", 400)];
        let parts = context_parts(&fixed, 10_000);
        let seen: Vec<_> = parts.iter().map(|part| (part.name.as_str(), part.tokens)).collect();
        assert_eq!(
            seen,
            [("System prompt", 1_000), ("System tools", 2_000), ("Memory files", 100), ("Messages", 6_900)],
            "what takes nothing is left out, and the conversation has the rest"
        );
        // Estimates over the count shrink to fit it; nothing counted, nothing to say.
        let tight = context_parts(&fixed, 1_000);
        assert_eq!(tight.iter().map(|part| part.tokens).sum::<u64>(), 1_000);
        assert!(context_parts(&fixed, 0).is_empty());
    }

    fn tool(id: &str, output: Option<&str>) -> Block {
        Block::Tool(ToolUse {
            id: id.into(),
            name: "read".into(),
            input: "{}".into(),
            output: output.map(str::to_owned),
            ..ToolUse::default()
        })
    }

    #[test]
    fn a_subagent_lives_inside_the_call_that_started_it() {
        let mut session = Session::new("a");
        session.prompt("go", "");
        session.attach(&["/shots/a.png".into()]);
        assert!(matches!(&session.entries[0], Entry::User { files, .. } if files == &["/shots/a.png"]));
        let call = |id: &str, name: &str| {
            AgentEvent::ToolCall(ToolUse { id: id.into(), name: name.into(), ..ToolUse::default() })
        };
        let sub = |event: AgentEvent| AgentEvent::Sub { parent: "a1".into(), event: Box::new(event) };
        for event in [
            call("a1", "Agent"),
            sub(AgentEvent::Text("Look".into())),
            sub(AgentEvent::Text("ing.".into())),
            sub(call("g1", "Glob")),
            AgentEvent::ToolResult { id: "g1".into(), output: "hello.txt".into(), is_error: false },
            AgentEvent::Activity { id: "a1".into(), text: "Done".into() },
            AgentEvent::Sub { parent: "nobody".into(), event: Box::new(AgentEvent::Text("lost".into())) },
            AgentEvent::Window(1_000_000),
            AgentEvent::Note("Summarised".into()),
            AgentEvent::Text("After.".into()),
        ] {
            session.apply(&event);
        }
        let Entry::Reply(reply) = &session.entries[1] else { panic!("a reply") };
        let Block::Tool(agent) = &reply.blocks[0] else { panic!("the call") };
        assert_eq!((agent.activity.as_str(), agent.sub.len()), ("Done", 2));
        assert!(matches!(&agent.sub[0], Block::Text { text } if text == "Looking."), "streamed pieces are one block");
        assert!(matches!(&agent.sub[1], Block::Tool(glob) if glob.output.as_deref() == Some("hello.txt")));
        assert_eq!(session.window, 1_000_000);
        // The note stands between the two parts of the reply, and no model is sent it.
        assert!(matches!(&session.entries[2], Entry::Note { text } if text == "Summarised"));
        assert!(matches!(&session.entries[3], Entry::Reply(reply) if reply.blocks.len() == 1));
        assert!(
            history(&session.entries, None, false)
                .iter()
                .all(|item| !matches!(item, InputItem::Message { text, .. } if text.contains("Summarised")))
        );
        assert_eq!(session.find_tool("g1").map(|tool| tool.name.clone()).as_deref(), Some("Glob"));
        assert!(session.find_tool("zz").is_none());
    }

    #[test]
    fn events_build_the_transcript() {
        let mut session = Session::new("a");
        session.prompt("  \nFix the parser please\nthanks", "");
        assert_eq!(session.title, "Fix the parser please");
        for event in [
            AgentEvent::ReplyStarted,
            AgentEvent::Thinking("Let me ".into()),
            AgentEvent::Thinking("look.".into()),
            AgentEvent::Text("Reading".into()),
            AgentEvent::Text(" it.".into()),
            AgentEvent::ToolCall(ToolUse {
                id: "t1".into(),
                name: "read".into(),
                input: "{}".into(),
                ..ToolUse::default()
            }),
            AgentEvent::Status("ignored".into()),
            AgentEvent::ReplyEnded {
                raw: vec![json!({ "type": "text" })],
                wire: Wire::Messages,
                model: "m".into(),
                usage: Usage::new(7, 3),
                cost: 0.5,
                problem: String::new(),
            },
            AgentEvent::ToolResult { id: "t1".into(), output: "fn main".into(), is_error: false },
            AgentEvent::ReplyStarted,
            AgentEvent::Text("Done.".into()),
            AgentEvent::Remote("remote-1".into()),
            AgentEvent::TurnEnded { problem: None },
        ] {
            session.apply(&event);
        }
        let Entry::Reply(first) = &session.entries[1] else { panic!("a reply") };
        assert_eq!(first.blocks[0], Block::Thinking { text: "Let me look.".into() });
        assert_eq!(first.blocks[1], Block::Text { text: "Reading it.".into() });
        assert_eq!(first.blocks[2], tool("t1", Some("fn main")));
        assert_eq!((first.model.as_str(), first.usage.output_tokens, first.raw.len()), ("m", 3, 1));
        assert_eq!((session.entries.len(), session.remote.as_str()), (3, "remote-1"));

        session.prompt("next", "");
        session.apply(&AgentEvent::Summarized("So far.".into()));
        assert!(matches!(&session.entries[3], Entry::Summary { text } if text == "So far."));
        assert!(matches!(&session.entries[4], Entry::User { text, .. } if text == "next"));
    }

    #[test]
    fn history_answers_every_call_and_starts_at_the_summary() {
        let raw = vec![
            json!({ "type": "thinking", "thinking": "", "signature": "s" }),
            json!({ "type": "tool_use", "id": "t1", "name": "read", "input": {} }),
        ];
        let entries = vec![
            Entry::User { text: "old".into(), note: String::new(), files: Vec::new(), by: Sender::default() },
            Entry::Summary { text: "Earlier.".into() },
            Entry::User { text: "hi".into(), note: "(on a call)".into(), files: Vec::new(), by: Sender::default() },
            Entry::from(Reply {
                blocks: vec![Block::Text { text: "Looking.".into() }, tool("server-1", Some("x")), tool("t1", None)],
                raw: raw.clone(),
                ..Reply::default()
            }),
        ];
        let claude = history(&entries, Some((Wire::Messages, "another-claude")), false);
        assert_eq!(claude[0], InputItem::text(Role::User, "Summary of the conversation so far:\n\nEarlier."));
        assert_eq!(claude[1], InputItem::text(Role::User, "(on a call)\n\nhi"));
        assert_eq!(claude[2], InputItem::Replay(raw), "Claude's API leaves out what another model cannot read");
        assert_eq!(
            claude[3],
            InputItem::ToolOutput { call_id: "t1".into(), output: INTERRUPTED.into(), is_error: true, picture: None }
        );
        assert_eq!(claude.len(), 4, "the server's own tool is not answered");

        for other in [history(&entries, None, false), history(&entries, Some((Wire::Chat, "m")), false)] {
            assert_eq!(other[2], InputItem::text(Role::Assistant, "Looking."));
            assert!(matches!(&other[3], InputItem::ToolCall(call) if call.call_id == "t1"), "no server call");
            assert!(matches!(&other[4], InputItem::ToolOutput { call_id, .. } if call_id == "t1"));
            assert_eq!(other.len(), 5);
        }
    }

    #[test]
    fn a_reply_goes_back_as_it_came_only_where_it_can() {
        let reply = |wire: Wire, model: &str, raw: Value| {
            Entry::from(Reply {
                blocks: vec![tool("c1", Some("fn main"))],
                raw: vec![raw],
                wire,
                model: model.into(),
                ..Reply::default()
            })
        };
        let chat = json!({ "role": "assistant", "content": null, "reasoning_content": "Hm.", "tool_calls": [{ "id": "c1", "type": "function", "function": { "name": "read", "arguments": "{}" } }] });
        let entries = [
            Entry::User { text: "go".into(), note: String::new(), files: Vec::new(), by: Sender::default() },
            reply(Wire::Chat, "deepseek-reasoner", chat.clone()),
        ];
        let same = history(&entries, Some((Wire::Chat, "deepseek-reasoner")), false);
        assert_eq!(same[1], InputItem::Replay(vec![chat]));
        assert!(matches!(&same[2], InputItem::ToolOutput { call_id, .. } if call_id == "c1"));
        // Another model, or another wire, gets text and calls.
        for (wire, model) in [
            (Wire::Chat, "deepseek-chat"),
            (Wire::Responses, "deepseek-reasoner"),
            (Wire::Messages, "deepseek-reasoner"),
        ] {
            let other = history(&entries, Some((wire, model)), false);
            assert!(matches!(&other[1], InputItem::ToolCall(call) if call.call_id == "c1"), "{wire:?} {model}");
        }
        let item = json!({ "type": "function_call", "call_id": "c1", "name": "read", "arguments": "{}" });
        let entries = [
            Entry::User { text: "go".into(), note: String::new(), files: Vec::new(), by: Sender::default() },
            reply(Wire::Responses, "gpt-5.6", item),
        ];
        let responses = history(&entries, Some((Wire::Responses, "gpt-5.6")), false);
        assert!(matches!(&responses[1], InputItem::Replay(_)) && responses.len() == 3);

        // A picture a result showed goes with it, every time.
        let mut session = Session::new("a");
        session.prompt("look", "");
        session.apply(&AgentEvent::ToolCall(ToolUse { id: "r1".into(), name: "read".into(), ..ToolUse::default() }));
        let picture = Picture { media_type: "image/png".into(), data: "AAAA".into() };
        session.apply(&AgentEvent::ToolPicture { id: "r1".into(), picture: picture.clone() });
        session.apply(&AgentEvent::ToolResult { id: "r1".into(), output: "A picture.".into(), is_error: false });
        let input = history(&session.entries, None, false);
        assert!(matches!(&input[2], InputItem::ToolOutput { picture: Some(shown), .. } if *shown == picture));

        // Anthropic refused the kept reasoning: Claude's replies go back plain from then on.
        let mut session = Session::new("a");
        session.entries = vec![reply(
            Wire::Messages,
            "claude-opus-5-5",
            json!({ "type": "tool_use", "id": "c1", "name": "read", "input": {} }),
        )];
        assert!(replays_kept(&session));
        session.apply(&AgentEvent::ForgetReplays);
        assert!(!replays_kept(&session));
        let refused = |message: &str| Error::Api {
            status: 400,
            code: None,
            message: message.into(),
            told: crate::error::Told::default(),
        };
        assert!(refuses_replay(&refused("messages.3.content.0: thinking block prefix binding mismatch")));
        assert!(!refuses_replay(&refused("max_tokens: must be less than 128000")));
    }

    #[test]
    fn a_model_that_refuses_pictures_is_shown_none_again() {
        let mut session = Session::new("a");
        session.prompt("look", "");
        session.apply(&AgentEvent::ToolCall(ToolUse { id: "r1".into(), name: "read".into(), ..ToolUse::default() }));
        let picture = Picture { media_type: "image/png".into(), data: "AAAA".into() };
        session.apply(&AgentEvent::ToolPicture { id: "r1".into(), picture });
        session.apply(&AgentEvent::ToolResult {
            id: "r1".into(),
            output: "shot.png: a PNG picture.".into(),
            is_error: false,
        });
        assert!(shows_pictures(&session));
        let refused = |status, message: &str| Error::Api {
            status,
            code: None,
            message: message.into(),
            told: crate::error::Told::default(),
        };
        for message in [
            "Failed to deserialize the JSON body: unknown variant `image_url`, expected `text`",
            "Invalid content type. image_url is only supported by certain models.",
            "model does not support images",
        ] {
            assert!(refuses_pictures(&refused(400, message)), "{message}");
        }
        assert!(!refuses_pictures(&refused(400, "Invalid tool schema")));
        assert!(!refuses_pictures(&refused(429, "image generation rate limit; only 5 per minute")));
        session.apply(&AgentEvent::Blind);
        assert!(session.blind && !shows_pictures(&session));
        let input = history(&session.entries, None, false);
        assert!(
            matches!(&input[2], InputItem::ToolOutput { picture: None, output, .. } if output.ends_with("it was not shown.)")),
            "{:?}",
            input[2]
        );
    }

    #[test]
    fn a_summary_mid_turn_takes_the_work_and_goes_on() {
        let mut session = Session::new("a");
        session.prompt("Refactor everything", "");
        assert!(!session.working());
        session.apply(&AgentEvent::Summarized("Before.".into()));
        assert!(matches!(&session.entries[0], Entry::Summary { .. }), "before the prompt, which it does not cover");
        session.apply(&AgentEvent::ReplyStarted);
        session.apply(&AgentEvent::ToolCall(ToolUse { id: "t1".into(), name: "read".into(), ..ToolUse::default() }));
        session.apply(&AgentEvent::ToolResult { id: "t1".into(), output: "fn main".into(), is_error: false });
        assert!(session.working());
        session.apply(&AgentEvent::Summarized("Read main; next the parser.".into()));
        assert!(matches!(session.entries.last(), Some(Entry::Summary { .. })), "after the turn's work");
        let input = history(&session.entries, None, false);
        assert_eq!(input.len(), 1);
        let InputItem::Message { role: Role::User, text } = &input[0] else { panic!("the summary") };
        assert!(text.contains("Read main") && text.ends_with("leaves off.)"));
    }

    #[test]
    fn the_task_list_and_questions_are_checked_and_read_back() {
        let list = json!({ "todos": [
            { "content": "Read the code", "status": "completed", "activeForm": "Reading the code" },
            { "content": "Fix the bug", "status": "in_progress", "activeForm": "Fixing the bug" },
            { "content": "Run the tests", "status": "pending" },
        ] });
        assert_eq!(todo(&list).unwrap(), "Task list saved: 1 done, 1 in progress, 1 to do.");
        assert!(todo(&json!({ "todos": [{ "content": "x", "status": "doing" }] })).unwrap_err().contains("`doing`"));
        assert!(todo(&json!({ "todos": [{ "status": "pending" }] })).is_err());
        assert!(todo(&json!({})).is_err());
        let mut session = Session::new("a");
        session.apply(&AgentEvent::ToolCall(ToolUse {
            id: "t".into(),
            name: TODO.into(),
            input: list.to_string(),
            output: Some("ok".into()),
            ..ToolUse::default()
        }));
        let todos = session.todos();
        assert_eq!(todos.len(), 3);
        assert_eq!((todos[1].doing.as_str(), todos[1].state), ("Fixing the bug", crate::session::TodoState::Active));

        let asked = json!({ "questions": [
            { "question": "Which database?", "header": "Database", "options": [{ "label": "SQLite" }, { "label": "Postgres" }] },
            { "question": "Which tests?", "header": "Tests", "options": [{ "label": "Unit" }, { "label": "Live" }], "multiSelect": true },
        ] });
        let questions = questions(&asked).unwrap();
        assert_eq!(questions, ["Which database?", "Which tests?"]);
        assert!(super::questions(&json!({ "questions": [] })).is_err());
        let updated =
            json!({ "answers": { "Which database?": "SQLite", "Which tests?": ["Unit", "Live"] } }).to_string();
        assert_eq!(
            answers(&questions, &updated),
            "The user answered:\n\n- Which database? SQLite\n- Which tests? Unit, Live"
        );
        assert!(answers(&questions, "{}").contains("(no answer)"));
    }

    #[test]
    fn approvals_reach_whoever_waits_for_them() {
        let (control, inbox) = Control::new();
        control.decide("b", Verdict::Allow);
        control.decide("a", Verdict::Deny("no".into()));
        // Two subagents wait side by side: each gets its own answer, whichever came first.
        std::thread::scope(|scope| {
            let a = scope.spawn(|| inbox.verdict("a"));
            let b = scope.spawn(|| inbox.verdict("b"));
            assert_eq!(a.join().unwrap(), Some(Verdict::Deny("no".into())));
            assert_eq!(b.join().unwrap(), Some(Verdict::Allow));
        });
        drop(control);
        assert_eq!(inbox.verdict("c"), None, "nobody left to answer");
    }

    #[test]
    fn control_stops_and_answers() {
        let (control, inbox) = Control::new();
        control.decide("other", Verdict::Allow);
        control.decide("t1", Verdict::Deny("no".into()));
        assert_eq!(inbox.verdict("t1"), Some(Verdict::Deny("no".into())));
        assert!(inbox.pause(Duration::from_millis(1)));
        control.stop();
        assert_eq!(inbox.verdict("t2"), None);
        assert!(!inbox.pause(Duration::from_secs(5)));
    }

    #[test]
    fn a_follow_up_is_read_after_the_tool_results_it_waited_for() {
        let (control, inbox) = Control::new();
        let mut session = Session::new("a");
        session.prompt("Fix the bug", "");
        session.apply(&AgentEvent::ReplyStarted);
        session.apply(&AgentEvent::ToolCall(ToolUse { id: "t1".into(), name: "read".into(), ..ToolUse::default() }));
        // Handed over while the tool runs.
        control.follow_up(FollowUp { id: "f1".into(), text: "Also check the tests.".into(), ..FollowUp::default() });
        session.apply(&AgentEvent::ToolResult { id: "t1".into(), output: "fn main".into(), is_error: false });
        let mut seen = Vec::new();
        let mut emit = |session: &mut Session, event: AgentEvent| {
            session.apply(&event);
            seen.push(event);
        };
        assert!(ApiEngine::take_follow_ups(&mut session, &inbox, &mut emit));
        assert!(!ApiEngine::take_follow_ups(&mut session, &inbox, &mut emit), "taken once");
        // A stopped turn takes nothing in: the app sends it again.
        assert!(!control.take_back("f1"), "read already");
        control.follow_up(FollowUp { id: "f3".into(), ..FollowUp::default() });
        assert!(control.take_back("f3") && !control.take_back("f3"), "never read, and back once");
        control.follow_up(FollowUp { id: "f2".into(), ..FollowUp::default() });
        control.stop();
        assert!(!ApiEngine::take_follow_ups(&mut session, &inbox, &mut emit));
        assert!(matches!(&seen[..], [AgentEvent::FollowUp { id, note, .. }] if id == "f1" && note == FOLLOW_UP));
        // The model reads it after the result, with the note that says when it came; nothing before changed.
        for replay in [Some((Wire::Messages, "m")), None] {
            let input = history(&session.entries, replay, false);
            let n = input.len();
            assert!(matches!(&input[n - 2], InputItem::ToolOutput { call_id, .. } if call_id == "t1"));
            let InputItem::Message { role: Role::User, text } = &input[n - 1] else { panic!("the follow-up is last") };
            assert_eq!(text, &format!("{FOLLOW_UP}\n\nAlso check the tests."));
        }
    }

    /// A provider on this computer that answers Chat Completions requests
    /// as `answer` says, each connection on a thread of its own; returns its
    /// address.
    fn fake_provider(answer: impl Fn(&Value) -> Vec<Value> + Send + Sync + 'static) -> String {
        use std::io::{BufRead as _, BufReader, Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/v1", listener.local_addr().unwrap());
        let answer = Arc::new(answer);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let answer = Arc::clone(&answer);
                std::thread::spawn(move || {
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
                    let mut body = vec![0; length];
                    reader.read_exact(&mut body).unwrap();
                    let request: Value = serde_json::from_slice(&body).unwrap();
                    let chunks = answer(&request);
                    // A first chunk with a `status` is a refusal, its `body` the error and its `headers` lines of it.
                    let out = if let Some(status) = chunks.first().and_then(|chunk| chunk["status"].as_u64()) {
                        let body = chunks[0]["body"].to_string();
                        let headers = chunks[0]["headers"].as_str().unwrap_or_default();
                        format!(
                            "HTTP/1.1 {status} Refused\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{headers}\r\n{body}",
                            body.len()
                        )
                    } else {
                        let mut out = String::from(
                            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
                        );
                        // A chunk that says `cut` hangs up there: the reply never ends.
                        let whole = chunks.iter().all(|chunk| chunk.get("cut").is_none());
                        for chunk in chunks.iter().take_while(|chunk| chunk.get("cut").is_none()) {
                            let _ = write!(out, "data: {chunk}\n\n");
                        }
                        if whole {
                            out.push_str("data: [DONE]\n\n");
                        }
                        out
                    };
                    let mut stream = stream;
                    let _ = stream.write_all(out.as_bytes());
                });
            }
        });
        address
    }

    /// The chunks of a reply that says `words` and ends.
    fn says(words: &str) -> Vec<Value> {
        vec![
            json!({ "choices": [{ "delta": { "content": words } }] }),
            json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }], "usage": { "prompt_tokens": 100, "completion_tokens": 5 } }),
        ]
    }

    /// The chunks of a reply that breaks off after `words`: the connection
    /// closes on it without its end.
    fn breaks_after(words: &str) -> Vec<Value> {
        vec![json!({ "choices": [{ "delta": { "content": words } }] }), json!({ "cut": true })]
    }

    /// A refusal with `status` that says `message`.
    fn refuses(status: u16, message: &str) -> Vec<Value> {
        vec![json!({ "status": status, "body": { "error": { "message": message, "type": "invalid_request_error" } } })]
    }

    /// What a conversation holds, a line per entry: a reply with what it
    /// said, `failed` where it ended badly.
    fn shape(session: &Session) -> Vec<String> {
        let line = |entry: &Entry| match entry {
            Entry::User { text, .. } => format!("user: {text}"),
            Entry::Reply(reply) => {
                let said = reply.blocks.iter().filter_map(|block| match block {
                    Block::Text { text } => Some(text.as_str()),
                    _ => None,
                });
                format!("{}: {}", if reply.problem.is_empty() { "reply" } else { "failed" }, said.collect::<String>())
            }
            Entry::Summary { text } => format!("summary: {text}"),
            Entry::Note { text } => format!("note: {text}"),
        };
        session.entries.iter().map(line).collect()
    }

    /// Runs one turn on "Hi" through `client`, with the engine as `change`
    /// leaves it. Returns the engine's conversation, the app's (which only
    /// hears the events, as the app does) and the events.
    fn turn_through(client: Client, change: impl FnOnce(&mut ApiEngine)) -> (Session, Session, Vec<AgentEvent>) {
        let mut engine = engine_in(&std::env::temp_dir(), client, Autonomy::Full);
        change(&mut engine);
        let (_control, inbox) = Control::new();
        let mut session = Session::new("a");
        session.prompt("Hi", "");
        let (mut heard, mut events) = (session.clone(), Vec::new());
        engine.run(&mut session, &inbox, &mut |event| {
            heard.apply(&event);
            events.push(event);
        });
        (session, heard, events)
    }

    /// How the turn that gave `events` ended: its problem, if it had one.
    fn ending(events: &[AgentEvent]) -> Option<String> {
        let Some(AgentEvent::TurnEnded { problem }) = events.last() else {
            panic!("the turn ends: {:?}", events.last())
        };
        problem.clone()
    }

    /// A provider that answers as `answer` says, with every request it was
    /// sent kept to look at.
    fn recording_provider(
        answer: impl Fn(&Value) -> Vec<Value> + Send + Sync + 'static,
    ) -> (String, Arc<Mutex<Vec<Value>>>) {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        let address = fake_provider(move |request| {
            seen.lock().unwrap().push(request.clone());
            answer(request)
        });
        (address, requests)
    }

    /// Whether the newest message of `request` is the user's and starts with `words`.
    fn ends_with_user(request: &Value, words: &str) -> bool {
        let last = request["messages"].as_array().and_then(|messages| messages.last());
        last.is_some_and(|last| {
            last["role"] == "user" && last["content"].as_str().is_some_and(|said| said.starts_with(words))
        })
    }

    #[test]
    fn a_reply_that_breaks_off_is_taken_back_and_asked_for_again() {
        use std::sync::atomic::AtomicUsize;
        // The first answer breaks off halfway; asked again, the provider gives it whole.
        let answered = AtomicUsize::new(0);
        let (address, requests) = recording_provider(move |_| {
            if answered.fetch_add(1, Ordering::SeqCst) == 0 { breaks_after("Half a") } else { says("Whole.") }
        });
        let (session, heard, events) = turn_through(Client::new(&address, None), |_| {});
        assert_eq!(ending(&events), None);
        assert_eq!(requests.lock().unwrap().len(), 2);
        assert!(events.contains(&AgentEvent::Text("Half a".into())), "it was shown as it came");
        assert!(events.contains(&AgentEvent::TakenBack), "and taken back when it broke off");
        assert_eq!(shape(&session), ["user: Hi", "reply: Whole."]);
        assert_eq!(shape(&heard), shape(&session), "the app's conversation is the engine's");

        // One that keeps breaking off is given up on, with what it last showed left to read.
        let (address, requests) = recording_provider(|_| breaks_after("Half a"));
        let (session, heard, events) = turn_through(Client::new(&address, None), |_| {});
        assert_eq!(requests.lock().unwrap().len(), 1 + BROKEN);
        assert!(ending(&events).is_some_and(|problem| problem.contains("closed before the reply was complete")));
        assert_eq!(shape(&session), ["user: Hi", "failed: Half a"]);
        assert_eq!(shape(&heard), shape(&session));

        // A request that is refused before it says anything leaves nothing behind, in either.
        let (address, requests) = recording_provider(|_| refuses(503, "Busy"));
        let (session, heard, events) = turn_through(Client::new(&address, None), |_| {});
        assert_eq!(requests.lock().unwrap().len(), 1 + RETRIES.len());
        assert_eq!(ending(&events).as_deref(), Some("Busy (HTTP 503)"));
        assert_eq!(shape(&session), ["user: Hi", "failed: "]);
        assert_eq!(shape(&heard), shape(&session), "no empty reply for each time it was asked");
    }

    #[test]
    fn a_picture_for_a_model_that_takes_none_goes_by_its_path() {
        let dir = std::env::temp_dir().join(format!("atroxabot-blind-{}", crate::session::new_id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let shot = dir.join("shot.png").display().to_string();
        std::fs::write(&shot, [1, 2, 3]).expect("write");
        let asks = |files: &[&str]| {
            let mut session = Session::new("a");
            let files = files.iter().map(|&file| file.to_owned()).collect();
            session.entries.push(Entry::User {
                text: "What is this?".into(),
                note: String::new(),
                files,
                by: Sender::default(),
            });
            session
        };
        // As the request is made: the picture itself, or for a model that takes none its path and why.
        let session = asks(&[&shot, "notes.md"]);
        let seen = history(&session.entries, None, false);
        assert!(matches!(&seen[..], [InputItem::Image { .. }, InputItem::Message { .. }]), "{seen:?}");
        let said = |input: &[InputItem]| match input {
            [InputItem::Message { text, .. }] => text.clone(),
            other => panic!("one message: {other:?}"),
        };
        let named = said(&history(&session.entries, None, true));
        assert!(named.contains(&format!("- {shot}\n- notes.md")) && named.ends_with(NAMED_ONLY), "{named}");
        assert!(!said(&history(&asks(&["notes.md"]).entries, None, true)).contains("pictures"));

        // A provider that refuses the picture is asked again without it, and none goes from then on.
        let (address, requests) = recording_provider(|request| {
            if request["messages"].to_string().contains("image_url") {
                refuses(400, "Failed to deserialize the JSON body: unknown variant `image_url`, expected `text`")
            } else {
                says("I cannot look at it.")
            }
        });
        let turn = |engine: &ApiEngine, session: &mut Session| {
            let (_control, inbox) = Control::new();
            let mut events = Vec::new();
            engine.run(session, &inbox, &mut |event| events.push(event));
            ending(&events)
        };
        let mut engine = engine_in(&dir, Client::new(&address, None), Autonomy::Full);
        let mut session = asks(&[&shot]);
        assert_eq!(turn(&engine, &mut session), None);
        assert!(session.blind);
        assert_eq!(shape(&session), ["user: What is this?", "reply: I cannot look at it."]);
        let last = |requests: &Mutex<Vec<Value>>| {
            let requests = requests.lock().unwrap();
            let messages = requests.last().and_then(|request| request["messages"].as_array()).cloned();
            (requests.len(), messages.unwrap_or_default().last().map(|last| last["content"].to_string()))
        };
        let (asked, sent) = last(&requests);
        assert_eq!(asked, 2, "refused once");
        assert!(sent.is_some_and(|sent| sent.contains("shot.png") && sent.contains("cannot look at pictures")));

        // A model its provider lists without pictures is never sent one.
        requests.lock().unwrap().clear();
        engine.workspace.blind = true;
        let mut session = asks(&[&shot]);
        assert_eq!(turn(&engine, &mut session), None);
        assert_eq!(last(&requests).0, 1);
        assert!(!session.blind, "nothing was refused");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_reply_costs_what_its_hour_charges() {
        let deepseek = Client::new("https://api.deepseek.com", None);
        let mut engine = engine_in(&std::env::temp_dir(), deepseek, Autonomy::Ask);
        engine.pricing = Some(Model { input_cost_per_million: 1.0, output_cost_per_million: 2.0, ..Model::default() });
        let usage = Usage::new(1_000_000, 500_000);
        // Friday 1 March 2024 (UTC): at noon, and at two that night.
        let (noon, night) = (1_709_251_200 + 12 * 3600, 1_709_251_200 + 2 * 3600);
        assert!((engine.cost_at(usage, noon) - 2.0).abs() < 1e-9);
        assert!((engine.cost_at(usage, night) - 4.0).abs() < 1e-9, "DeepSeek's peak hours cost double");
        engine.client = Client::new("https://openrouter.ai/api/v1", None);
        assert!((engine.cost_at(usage, night) - 2.0).abs() < 1e-9, "and only DeepSeek's");
    }

    #[test]
    fn a_broken_reply_is_asked_for_again_while_it_can_be_taken_back() {
        let (unread, shown, whole) = ((false, true), (true, false), (false, false));
        // A request that failed before its reply began: as often as there are waits.
        assert!(may_retry(whole, false, BROKEN + 5) && may_retry(whole, true, BROKEN + 5));
        // The turn's own reply that broke off: a few times.
        assert!(may_retry(shown, false, 0) && may_retry(unread, false, BROKEN - 1));
        assert!(!may_retry(shown, false, BROKEN) && !may_retry(unread, false, BROKEN));
        // A subagent's: only while nothing of it was shown.
        assert!(may_retry(unread, true, 0) && !may_retry(unread, true, BROKEN));
        assert!(!may_retry(shown, true, 0) && !may_retry((true, true), true, 0));
    }

    #[test]
    fn a_failure_no_reply_says_gets_a_reply_to_say_it() {
        // The prompt alone is too much for the model: no reply began, and nothing can be summarised.
        let full =
            "This model's maximum context length is 8192 tokens. However, your messages resulted in 9000 tokens.";
        let (address, requests) = recording_provider(move |_| refuses(400, full));
        let (session, heard, events) = turn_through(Client::new(&address, None), |_| {});
        assert_eq!(requests.lock().unwrap().len(), 1);
        let problem = ending(&events).expect("the turn failed");
        assert!(problem.contains("does not fit"), "{problem}");
        assert_eq!(shape(&session), ["user: Hi", "failed: "]);
        assert_eq!(shape(&heard), shape(&session));
        let Some(Entry::Reply(reply)) = heard.entries.last() else { panic!("a reply") };
        assert_eq!(reply.problem, problem, "where the app reads it");

        // A reply DeepSeek's servers gave up on is asked for again, as one that broke off is.
        let answered = std::sync::atomic::AtomicUsize::new(0);
        let (address, requests) = recording_provider(move |_| {
            if answered.fetch_add(1, Ordering::SeqCst) > 0 {
                return says("Whole.");
            }
            vec![
                json!({ "choices": [{ "delta": { "content": "Half a" } }] }),
                json!({ "choices": [{ "delta": {}, "finish_reason": "insufficient_system_resource" }] }),
            ]
        });
        let (session, heard, events) = turn_through(Client::new(&address, None), |_| {});
        assert_eq!((ending(&events), requests.lock().unwrap().len()), (None, 2));
        assert_eq!(shape(&session), ["user: Hi", "reply: Whole."]);
        assert_eq!(shape(&heard), shape(&session));
    }

    #[test]
    fn a_reply_cut_off_at_the_output_limit_is_carried_on_from() {
        // It was writing a file when the limit cut it off: half a call, which never runs.
        let cut = |words: &str| {
            let call = json!({ "index": 0, "id": "w1", "function": { "name": "write", "arguments": "{\"path\":\"a.txt\",\"content\":\"hal" } });
            vec![
                json!({ "choices": [{ "delta": { "content": words } }] }),
                json!({ "choices": [{ "delta": { "tool_calls": [call] } }] }),
                json!({ "choices": [{ "delta": {}, "finish_reason": "length" }], "usage": { "prompt_tokens": 100, "completion_tokens": 9 } }),
            ]
        };
        let (address, requests) = recording_provider(move |request| {
            if ends_with_user(request, "(Your reply was cut off") { says("Part two.") } else { cut("Part one. ") }
        });
        let (session, heard, events) = turn_through(Client::new(&address, None), |_| {});
        assert_eq!(ending(&events), None, "the turn goes on by itself");
        assert_eq!(shape(&session), ["user: Hi", "failed: Part one. ", "reply: Part two."]);
        assert_eq!(shape(&heard), shape(&session));
        assert!(!events.iter().any(|event| matches!(event, AgentEvent::ToolCall(_))), "half a call is no call");
        let requests = requests.lock().unwrap();
        let messages = requests[1]["messages"].as_array().unwrap();
        let roles: Vec<&str> = messages.iter().map(|message| message["role"].as_str().unwrap()).collect();
        assert_eq!(roles, ["system", "user", "assistant", "user"]);
        assert_eq!(messages[2]["content"], "Part one. ", "what it had said goes back, without the half call");
        assert!(messages[2].get("tool_calls").is_none());
        // The first request is the start of the second: the provider's cache holds.
        assert_eq!(requests[0]["messages"].as_array().unwrap()[..], messages[..2]);

        // A model that is cut off every time is not asked for ever.
        let (address, requests) = recording_provider(move |_| cut("More. "));
        let (session, _, events) = turn_through(Client::new(&address, None), |_| {});
        assert_eq!(requests.lock().unwrap().len(), 1 + CUT_OFFS);
        assert_eq!(ending(&events).as_deref(), Some(CUT_OFF));
        assert_eq!(session.entries.len(), 2 + CUT_OFFS);
    }

    #[test]
    fn a_reply_that_says_nothing_is_asked_for_once_more() {
        use std::sync::atomic::AtomicUsize;
        let silent = || {
            vec![
                json!({ "choices": [{ "delta": { "reasoning_content": "Hm." } }] }),
                json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }], "usage": { "prompt_tokens": 100, "completion_tokens": 7 } }),
            ]
        };
        let lists = || {
            let call = json!({ "index": 0, "id": "l1", "function": { "name": "list", "arguments": "{}" } });
            vec![
                json!({ "choices": [{ "delta": { "tool_calls": [call] } }] }),
                json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }], "usage": { "prompt_tokens": 100, "completion_tokens": 5 } }),
            ]
        };
        // It thinks and says nothing, before its work and again after it: each is asked for again.
        let answered = AtomicUsize::new(0);
        let (address, requests) = recording_provider(move |_| match answered.fetch_add(1, Ordering::SeqCst) {
            0 | 2 => silent(),
            1 => lists(),
            _ => says("Here."),
        });
        let priced = |engine: &mut ApiEngine| {
            engine.pricing =
                Some(Model { input_cost_per_million: 1.0, output_cost_per_million: 2.0, ..Model::default() });
        };
        let (session, heard, events) = turn_through(Client::new(&address, None), priced);
        assert_eq!(ending(&events), None);
        assert_eq!(requests.lock().unwrap().len(), 4);
        assert_eq!(shape(&session), ["user: Hi", "reply: ", "reply: Here."]);
        assert_eq!(shape(&heard), shape(&session));
        // What the empty ones used is counted all the same.
        let asides: Vec<(&str, Usage, f64)> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::Aside { model, usage, cost } => Some((model.as_str(), *usage, *cost)),
                _ => None,
            })
            .collect();
        assert_eq!(asides.len(), 2, "counted apart");
        for (model, usage, cost) in asides {
            assert_eq!((model, usage), ("fake", Usage::new(100, 7)));
            assert!((cost - 114e-6).abs() < 1e-12, "{cost}");
        }

        // Nothing twice in a row is the answer: the turn says so instead of ending without a word.
        let (address, requests) = recording_provider(move |_| silent());
        let (session, heard, events) = turn_through(Client::new(&address, None), |_| {});
        assert_eq!(requests.lock().unwrap().len(), 2);
        assert_eq!(ending(&events).as_deref(), Some(NOTHING));
        assert_eq!(shape(&session), ["user: Hi", "failed: "]);
        assert_eq!(shape(&heard), shape(&session));
    }

    #[test]
    fn summarising_asks_the_way_the_turn_does() {
        // A model with a context so small that one tool call fills it.
        let small = |engine: &mut ApiEngine| {
            engine.pricing = Some(Model {
                context_window: 60,
                input_cost_per_million: 1.0,
                output_cost_per_million: 1.0,
                ..Model::default()
            });
        };
        let reads = || {
            let call = json!({ "index": 0, "id": "r1", "function": { "name": "list", "arguments": "{}" } });
            vec![
                json!({ "choices": [{ "delta": { "reasoning_content": "Let me look.", "tool_calls": [call] } }] }),
                json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }], "usage": { "prompt_tokens": 50, "completion_tokens": 5 } }),
            ]
        };
        let asks_summary = |request: &Value| ends_with_user(request, "The conversation is getting long.");
        let after_summary =
            |request: &Value| request["messages"].to_string().contains("Summary of the conversation so far");
        let summaries = |requests: &Mutex<Vec<Value>>| -> Vec<Value> {
            requests.lock().unwrap().iter().filter(|request| asks_summary(request)).cloned().collect()
        };

        let (address, requests) = recording_provider(move |request| {
            if asks_summary(request) {
                says("Listed the folder.")
            } else if after_summary(request) {
                says("Done.")
            } else {
                reads()
            }
        });
        let (session, heard, events) = turn_through(Client::new(&address, None), small);
        assert_eq!(ending(&events), None);
        assert_eq!(shape(&session), ["user: Hi", "reply: ", "summary: Listed the folder.", "reply: Done."]);
        assert_eq!(shape(&heard), shape(&session));
        let asked = summaries(&requests);
        assert_eq!(asked.len(), 1, "one request summarises");
        let (first, summary) = (&requests.lock().unwrap()[0], &asked[0]);
        assert_eq!(summary["tools"], first["tools"], "the turn's own tools");
        let messages = summary["messages"].as_array().unwrap();
        assert_eq!(messages[..2], first["messages"].as_array().unwrap()[..], "what the turn sent is its start");
        assert_eq!(messages[2]["reasoning_content"], "Let me look.", "the reply as it arrived");
        assert_eq!((&messages[3]["role"], messages.len()), (&json!("tool"), 5));
        // What it used is counted, though it is no reply.
        let asides: Vec<(Usage, f64)> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::Aside { usage, cost, .. } => Some((*usage, *cost)),
                _ => None,
            })
            .collect();
        assert_eq!(asides.len(), 1);
        assert_eq!(asides[0].0, Usage::new(100, 5));
        assert!((asides[0].1 - 105e-6).abs() < 1e-12);

        // A model that answers that with a call was not summarising: it is asked in plain words.
        let (address, requests) = recording_provider(move |request| {
            if asks_summary(request) {
                if request.get("tools").is_some() { reads() } else { says("Listed the folder.") }
            } else if after_summary(request) {
                says("Done.")
            } else {
                reads()
            }
        });
        let (session, _, events) = turn_through(Client::new(&address, None), small);
        assert_eq!(ending(&events), None);
        assert_eq!(shape(&session), ["user: Hi", "reply: ", "summary: Listed the folder.", "reply: Done."]);
        let asked = summaries(&requests);
        assert_eq!(asked.len(), 2);
        assert!(asked[0].get("tools").is_some() && asked[1].get("tools").is_none());
        let plain = asked[1]["messages"].as_array().unwrap();
        assert!(plain[2].get("reasoning_content").is_none(), "as text and calls: {}", plain[2]);
        assert_eq!(events.iter().filter(|event| matches!(event, AgentEvent::Aside { .. })).count(), 2);
    }

    #[test]
    fn a_conversation_that_outgrew_the_context_is_summarised_without_its_pictures() {
        let shot = std::env::temp_dir().join(format!("atroxabot-summed-{}.png", crate::session::new_id()));
        std::fs::write(&shot, [1, 2, 3]).expect("write");
        let (address, requests) = recording_provider(|_| says("They showed a screen."));
        let engine = engine_in(&std::env::temp_dir(), Client::new(&address, None), Autonomy::Full);
        let mut session = Session::new("a");
        session.prompt("What is this?", "");
        if let Some(Entry::User { files, .. }) = session.entries.last_mut() {
            files.push(shot.display().to_string());
        }
        session.entries.push(Entry::Reply(Arc::default()));
        session.prompt("And now?", "");
        let (_control, inbox) = Control::new();
        for (fits, pictures) in [(true, 1), (false, 0)] {
            let mut asked = session.clone();
            engine.compact(&mut asked, &[], &inbox, &mut |_, _| {}, fits).expect("a summary");
            let sent = requests.lock().unwrap().pop().expect("asked");
            assert_eq!(sent.to_string().matches("image_url\":{").count(), pictures, "{sent}");
        }
        let _ = std::fs::remove_file(&shot);
    }

    #[test]
    fn deepseek_is_asked_its_own_way() {
        let deepseek = |address: &str| {
            let mut client = Client::new(address, None);
            client.deepseek = true;
            client
        };
        // A balance that is used up is said in words that help.
        let address = fake_provider(|_| refuses(402, "Insufficient Balance"));
        let (session, heard, events) = turn_through(deepseek(&address), |_| {});
        assert_eq!(ending(&events).as_deref(), Some(crate::deepseek::OUT_OF_BALANCE));
        assert_eq!(shape(&heard), shape(&session));
        let Some(Entry::Reply(reply)) = session.entries.last() else { panic!("a reply") };
        assert_eq!(reply.problem, crate::deepseek::OUT_OF_BALANCE);
        // Anyone else's 402 is theirs to word.
        let (_, _, events) = turn_through(Client::new(&address, None), |_| {});
        assert_eq!(ending(&events).as_deref(), Some("Insufficient Balance (HTTP 402)"));

        // Should it refuse the reasoning that went back, the turn goes on without thinking.
        let refusal = "The `reasoning_content` in the thinking mode must be passed back to the API.";
        let (address, requests) = recording_provider(move |request| {
            if request["thinking"]["type"] == "disabled" { says("Hi.") } else { refuses(400, refusal) }
        });
        let (session, heard, events) = turn_through(deepseek(&address), |engine| {
            engine.effort = Some("high".into());
            engine.pricing = Some(Model { max_output_tokens: 393_216, ..Model::default() });
        });
        assert_eq!(ending(&events), None);
        let note = format!("note: {}", crate::deepseek::UNTHINKING);
        assert_eq!(shape(&session), ["user: Hi", note.as_str(), "reply: Hi."]);
        assert_eq!(shape(&heard), shape(&session));
        {
            let requests = requests.lock().unwrap();
            assert_eq!(requests.len(), 2);
            assert_eq!(requests[0]["thinking"], json!({ "type": "enabled" }));
            let asked = (&requests[0]["reasoning_effort"], &requests[0]["max_tokens"]);
            assert_eq!(asked, (&json!("high"), &json!(131_072)));
            assert!(requests[1].get("reasoning_effort").is_none());
        }
        // It stays that way: the next turn is not refused again, and says nothing more of it.
        assert!(session.unthinking && heard.unthinking);
        let mut engine = engine_in(&std::env::temp_dir(), deepseek(&address), Autonomy::Full);
        engine.effort = Some("high".into());
        let (_control, inbox) = Control::new();
        let mut session = session;
        session.prompt("And again", "");
        engine.run(&mut session, &inbox, &mut |_| {});
        assert_eq!(requests.lock().unwrap().len(), 3, "asked once, without thinking");
        assert_eq!(shape(&session)[2..], ["reply: Hi.", "user: And again", "reply: Hi."]);
        // Until the conversation is another, or its model is.
        session.keep_choice(&crate::Agent { model: "deepseek-flash".into(), ..crate::Agent::new("a") });
        assert!(!session.unthinking);
        // A model that is not in the provider's list is asked for no length of its own.
        let (address, requests) = recording_provider(|_| says("Hi."));
        let (_, _, events) = turn_through(deepseek(&address), |_| {});
        assert_eq!(ending(&events), None);
        assert!(requests.lock().unwrap()[0].get("max_tokens").is_none());

        // A provider that is not DeepSeek is sent none of it.
        let (address, requests) = recording_provider(|_| says("Hi."));
        let (_, _, events) = turn_through(Client::new(&address, None), |engine| engine.effort = Some("high".into()));
        assert_eq!(ending(&events), None);
        let request = &requests.lock().unwrap()[0];
        assert!(request.get("thinking").is_none() && request.get("max_tokens").is_none());
        assert_eq!(request["reasoning_effort"], "high");
    }

    #[test]
    fn deepseek_searches_the_web_for_its_agent() {
        use std::sync::atomic::AtomicUsize;
        let deepseek = |address: &str| {
            let mut client = Client::new(address, None);
            client.deepseek = true;
            client
        };
        // A provider whose model searches once and then answers, and whose search answers as `search` says.
        let provider = |search: fn(usize) -> Vec<Value>| {
            let searched = AtomicUsize::new(0);
            recording_provider(move |request| {
                if request.get("query").is_some() {
                    return search(searched.fetch_add(1, Ordering::SeqCst));
                }
                let answered =
                    request["messages"].as_array().is_some_and(|all| all.iter().any(|m| m["role"] == "tool"));
                if answered {
                    return says("Rust 1.94 is the newest.");
                }
                let call = json!({ "index": 0, "id": "s1", "function": { "name": "web_search", "arguments": "{\"query\":\"newest rust\",\"count\":3}" } });
                vec![
                    json!({ "choices": [{ "delta": { "tool_calls": [call] } }] }),
                    json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }], "usage": { "prompt_tokens": 50, "completion_tokens": 5 } }),
                ]
            })
        };
        let pages = |_| {
            vec![json!({ "status": 200, "body": { "results": [
            { "title": "Announcing Rust 1.94", "url": "https://blog.rust-lang.org/1.94", "summary": "Rust 1.94 is out.", "date": "2026-03-05T00:00:00+00:00" },
        ] } })]
        };
        let results = |events: &[AgentEvent]| -> Vec<(String, bool)> {
            let result = |event: &AgentEvent| match event {
                AgentEvent::ToolResult { output, is_error, .. } => Some((output.clone(), *is_error)),
                _ => None,
            };
            events.iter().filter_map(result).collect()
        };
        let costs = |events: &[AgentEvent]| -> Vec<f64> {
            let cost = |event: &AgentEvent| match event {
                AgentEvent::ReplyEnded { cost, .. } => Some(*cost),
                _ => None,
            };
            events.iter().filter_map(cost).collect()
        };
        let searches = |requests: &Mutex<Vec<Value>>| -> Vec<Value> {
            requests.lock().unwrap().iter().filter(|request| request.get("query").is_some()).cloned().collect()
        };

        // The tool is offered last, the search is asked as the model said, and its pages are what the model reads.
        let (address, requests) = provider(pages);
        let (session, heard, events) = turn_through(deepseek(&address), |_| {});
        assert_eq!(ending(&events), None);
        assert_eq!(shape(&session), ["user: Hi", "reply: ", "reply: Rust 1.94 is the newest."]);
        assert_eq!(shape(&heard), shape(&session));
        {
            let requests = requests.lock().unwrap();
            let names: Vec<&str> = requests[0]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|t| t["function"]["name"].as_str())
                .collect();
            assert_eq!(names.last(), Some(&"web_search"));
            assert_eq!(names.iter().filter(|name| **name == "web_search").count(), 1);
            assert_eq!(requests[0]["tools"], requests[2]["tools"], "the same list in every request");
        }
        assert_eq!(searches(&requests), [json!({ "query": "newest rust", "count": 3, "need_content": false })]);
        let page = "1. Announcing Rust 1.94\n   https://blog.rust-lang.org/1.94\n   2026-03-05\n   Rust 1.94 is out.\n";
        assert_eq!(results(&events), [(page.to_owned(), false)]);
        // It costs what DeepSeek charges for one, on the reply that read it.
        let spent = costs(&events);
        assert!(spent[0].abs() < f64::EPSILON && (spent[1] - crate::deepseek::SEARCH_PRICE).abs() < 1e-12, "{spent:?}");

        // One that finds nothing costs nothing.
        let (address, _) = provider(|_| vec![json!({ "status": 200, "body": { "results": [] } })]);
        let (_, _, events) = turn_through(deepseek(&address), |_| {});
        assert_eq!(results(&events), [("No pages found.".to_owned(), false)]);
        assert!(costs(&events).iter().all(|cost| cost.abs() < f64::EPSILON));

        // One that is too busy is asked again; the model never hears of it.
        let (address, requests) = provider(|nth| {
            if nth == 0 {
                refuses(429, "Too many searches")
            } else {
                vec![json!({ "status": 200, "body": { "results": [{ "title": "t", "url": "https://example.com/" }] } })]
            }
        });
        let (_, _, events) = turn_through(deepseek(&address), |_| {});
        assert_eq!(searches(&requests).len(), 2);
        assert_eq!(results(&events), [("1. t\n   https://example.com/\n".to_owned(), false)]);
        // One that stays busy is given up on after its waits, and nothing is paid for it.
        let (address, requests) = provider(|_| refuses(503, "Busy"));
        let (_, _, events) = turn_through(deepseek(&address), |_| {});
        assert_eq!(searches(&requests).len(), 1 + SEARCH_WAITS.len());
        assert_eq!(results(&events), [("The search failed: Busy (HTTP 503)".to_owned(), true)]);
        assert!(costs(&events).iter().all(|cost| cost.abs() < f64::EPSILON));
        // A balance that is used up is not asked about twice, and is said in words that help.
        let (address, requests) = provider(|_| refuses(402, "Insufficient Balance"));
        let (_, _, events) = turn_through(deepseek(&address), |_| {});
        assert_eq!(searches(&requests).len(), 1);
        let said = format!("The search failed: {}", crate::deepseek::OUT_OF_BALANCE);
        assert_eq!(results(&events), [(said, true)]);

        // Going online is the user's to allow: declined, nothing is searched.
        let (address, requests) = provider(pages);
        let engine = engine_in(&std::env::temp_dir(), deepseek(&address), Autonomy::Ask);
        let (control, inbox) = Control::new();
        control.decide("s1", Verdict::Deny(String::new()));
        let mut session = Session::new("a");
        session.prompt("Hi", "");
        let (mut events, mut asked) = (Vec::new(), Vec::new());
        engine.run(&mut session, &inbox, &mut |event| {
            if let AgentEvent::Permission(ask) = &event {
                asked.push((ask.tool.clone(), ask.summary.clone(), ask.always));
            }
            events.push(event);
        });
        assert_eq!(asked, [("web_search".to_owned(), "newest rust".to_owned(), true)]);
        assert!(searches(&requests).is_empty());
        assert_eq!(results(&events), [("The user declined this.".to_owned(), true)]);

        // A provider that is not DeepSeek is offered no search, and has none to run.
        let (address, requests) = provider(pages);
        let (_, _, events) = turn_through(Client::new(&address, None), |_| {});
        let offered = requests.lock().unwrap()[0]["tools"].to_string();
        assert!(!offered.contains("web_search"), "{offered}");
        assert!(searches(&requests).is_empty());
        assert_eq!(results(&events), [("there is no tool named `web_search`".to_owned(), true)]);
    }

    #[test]
    fn a_reply_that_is_not_replayed_goes_back_as_it_was_made() {
        let whole = Reply {
            blocks: vec![
                Block::Thinking { text: "Two files to read.".into() },
                Block::Text { text: "Reading both.".into() },
                tool("a", Some("one")),
                tool("b", Some("two")),
            ],
            ..Reply::default()
        };
        let cut = Reply {
            blocks: vec![
                Block::Thinking { text: "Now the long one.".into() },
                Block::Text { text: "fn main() {".into() },
            ],
            problem: CUT_OFF.into(),
            ..Reply::default()
        };
        let silent = Reply { blocks: vec![Block::Thinking { text: "Hm.".into() }], ..Reply::default() };
        let entries = [
            Entry::User { text: "go".into(), note: String::new(), files: Vec::new(), by: Sender::default() },
            Entry::from(whole),
            Entry::from(cut),
            Entry::from(silent),
        ];
        let call = |id: &str| {
            InputItem::ToolCall(ToolCall { call_id: id.into(), name: "read".into(), arguments: "{}".into() })
        };
        let output = |id: &str, said: &str| InputItem::ToolOutput {
            call_id: id.into(),
            output: said.into(),
            is_error: false,
            picture: None,
        };
        let made = vec![
            InputItem::text(Role::User, "go"),
            InputItem::Thought("Two files to read.".into()),
            InputItem::text(Role::Assistant, "Reading both."),
            call("a"),
            call("b"),
            output("a", "one"),
            output("b", "two"),
            InputItem::Thought("Now the long one.".into()),
            InputItem::text(Role::Assistant, "fn main() {"),
            InputItem::text(Role::User, CUT_OFF_NOTE),
        ];
        assert_eq!(
            history(&entries, Some((Wire::Chat, "m")), false),
            made,
            "its calls together, a thought only with a reply"
        );
        // Only Chat Completions has a provider that wants the thoughts back.
        let plain: Vec<InputItem> = made.into_iter().filter(|item| !matches!(item, InputItem::Thought(_))).collect();
        for sent_to in [None, Some((Wire::Messages, "m")), Some((Wire::Responses, "m"))] {
            assert_eq!(history(&entries, sent_to, false), plain, "{sent_to:?}");
        }
    }

    /// An engine working in `dir` through `client`.
    fn engine_in(dir: &std::path::Path, client: Client, autonomy: Autonomy) -> ApiEngine {
        ApiEngine {
            client,
            model: "fake".into(),
            effort: None,
            system: "You are Scout.".into(),
            workspace: Workspace::new(dir, None),
            autonomy,
            web: false,
            pricing: None,
            approved: Arc::default(),
            mcp: None,
        }
    }

    #[test]
    fn a_failed_request_is_sent_again_as_the_server_says() {
        use std::sync::atomic::AtomicUsize;
        // How often the provider was asked, and how the turn ended, when it first refuses with `refusal`.
        let turn = |refusal: Value| {
            let asked = Arc::new(AtomicUsize::new(0));
            let count = Arc::clone(&asked);
            let address = fake_provider(move |_| {
                if count.fetch_add(1, Ordering::SeqCst) == 0 { vec![refusal.clone()] } else { says("Hello.") }
            });
            let engine = engine_in(&std::env::temp_dir(), Client::new(&address, None), Autonomy::Full);
            let (_control, inbox) = Control::new();
            let mut session = Session::new("a");
            session.prompt("Hi", "");
            let mut last = None;
            engine.run(&mut session, &inbox, &mut |event| last = Some(event));
            let Some(AgentEvent::TurnEnded { problem }) = last else { panic!("the turn ends: {last:?}") };
            (asked.load(Ordering::SeqCst), problem)
        };
        let refusal = |status: u16, headers: &str| json!({ "status": status, "headers": headers, "body": { "error": { "message": "Busy" } } });
        assert_eq!(turn(refusal(409, "retry-after-ms: 20\r\n")), (2, None));
        assert_eq!(
            turn(refusal(529, "x-should-retry: false\r\nrequest-id: req_1\r\n")),
            (1, Some("Busy (HTTP 529, request req_1)".to_owned()))
        );
    }

    #[test]
    fn a_lead_has_the_app_answer_its_tools_and_no_other_session_has_them() {
        let address = fake_provider(|request| {
            let offered = request["tools"].as_array().cloned().unwrap_or_default();
            let has = |name: &str| offered.iter().any(|tool| tool["function"]["name"] == name);
            if !crate::lead::NAMES.into_iter().all(has) {
                assert!(!crate::lead::NAMES.into_iter().any(has), "all of them or none");
                return says("I have no such tools.");
            }
            let messages = request["messages"].as_array().cloned().unwrap_or_default();
            if let Some(answer) = messages.last().filter(|message| message["role"] == "tool") {
                return says(answer["content"].as_str().unwrap_or_default());
            }
            let call = json!({ "index": 0, "id": "h1", "function": { "name": "list_sessions", "arguments": "{}" } });
            vec![
                json!({ "choices": [{ "delta": { "tool_calls": [call] } }] }),
                json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }] }),
            ]
        });
        let dir = std::env::temp_dir().join(format!("atroxabot-lead-loop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let engine = engine_in(&dir, Client::new(&address, None), Autonomy::Ask);
        let last = |session: &Session| match session.entries.last() {
            Some(Entry::Reply(reply)) => reply.blocks.iter().rev().find_map(|block| match block {
                Block::Text { text } => Some(text.clone()),
                _ => None,
            }),
            _ => None,
        };

        let (control, inbox) = Control::new();
        let mut session = Session::new("a");
        session.lead = Some(crate::Lead::default());
        session.prompt("What goes on?", "");
        let mut asked = false;
        engine.run(&mut session, &inbox, &mut |event| match event {
            AgentEvent::Host { id, name, .. } => {
                assert_eq!((id.as_str(), name.as_str()), ("h1", "list_sessions"));
                control.decide(&id, Verdict::Answer("Two sessions, both done.".into()));
            }
            AgentEvent::Permission(_) => asked = true,
            _ => {}
        });
        assert_eq!(last(&session).as_deref(), Some("Two sessions, both done."));
        assert!(!asked, "what its tools do is held to the app's rules: the user is not asked about a call");

        let (_control, inbox) = Control::new();
        let mut session = Session::new("a");
        session.prompt("What goes on?", "");
        engine.run(&mut session, &inbox, &mut |_| {});
        assert_eq!(last(&session).as_deref(), Some("I have no such tools."));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn subagents_work_side_by_side_and_answer_their_calls() {
        use std::sync::atomic::AtomicUsize;
        let (busy, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (busy_now, most_seen) = (Arc::clone(&busy), Arc::clone(&most));
        let address = fake_provider(move |request| {
            let messages = request["messages"].as_array().cloned().unwrap_or_default();
            let said = |message: &Value| message["content"].as_str().unwrap_or_default().to_owned();
            if messages.iter().any(|message| said(message).contains("You are a subagent")) {
                // A subagent: it takes a moment, so two that run side by side overlap.
                let now = busy_now.fetch_add(1, Ordering::SeqCst) + 1;
                most_seen.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(400));
                busy_now.fetch_sub(1, Ordering::SeqCst);
                let place = if messages.iter().any(|message| said(message).contains("Look in A")) {
                    "A holds 1."
                } else {
                    "B holds 2."
                };
                return says(place);
            }
            if messages.last().is_some_and(|message| message["role"] == "tool") {
                return says("Both done.");
            }
            let call = |index: u64, id: &str, name: &str, arguments: Value| json!({ "index": index, "id": id, "function": { "name": name, "arguments": arguments.to_string() } });
            let todos = json!({ "todos": [{ "content": "Look", "status": "in_progress", "activeForm": "Looking" }] });
            vec![
                json!({ "choices": [{ "delta": { "tool_calls": [
                    call(0, "t1", TODO, todos),
                    call(1, "a1", AGENT, json!({ "description": "Look in A", "prompt": "Look in A" })),
                    call(2, "a2", AGENT, json!({ "description": "Look in B", "prompt": "Look in B" })),
                ] } }] }),
                json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }] }),
            ]
        });
        let dir = std::env::temp_dir().join(format!("atroxabot-subagents-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let engine = engine_in(&dir, Client::new(&address, None), Autonomy::Full);
        let (_control, inbox) = Control::new();
        let mut session = Session::new("a");
        session.prompt("Go", "");
        let mut events = Vec::new();
        engine.run(&mut session, &inbox, &mut |event| events.push(event));

        assert!(matches!(events.last(), Some(AgentEvent::TurnEnded { problem: None })), "{:?}", events.last());
        assert_eq!(session.system, "You are Scout.", "the prompt is kept with the session");
        assert!(most.load(Ordering::SeqCst) >= 2, "the subagents worked side by side");
        let Entry::Reply(first) = &session.entries[1] else { panic!("the reply that started them") };
        let answers: Vec<(&str, Option<&str>, &str)> = first
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Tool(call) if call.name == AGENT => {
                    Some((call.id.as_str(), call.output.as_deref(), call.activity.as_str()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(answers, [("a1", Some("A holds 1."), "Done"), ("a2", Some("B holds 2."), "Done")]);
        let Some(Block::Tool(agent)) =
            first.blocks.iter().find(|block| matches!(block, Block::Tool(call) if call.id == "a1"))
        else {
            panic!("the subagent's call")
        };
        assert!(
            matches!(&agent.sub[..], [Block::Text { text }] if text == "A holds 1."),
            "what it said is part of its call"
        );
        assert_eq!(session.todos().len(), 1);
        let spent = events.iter().filter(|event| matches!(event, AgentEvent::Sub { event, .. } if matches!(**event, AgentEvent::ReplyEnded { .. }))).count();
        assert_eq!(spent, 2, "what the subagents used is reported apart");
        let Some(Entry::Reply(last)) = session.entries.last() else { panic!("the final reply") };
        assert!(matches!(&last.blocks[..], [Block::Text { text }] if text == "Both done."));
        assert_eq!((last.wire, last.raw.len()), (Wire::Chat, 1), "kept as it arrived, to go back to the same model");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_reply_over_messages_says_until_when_its_cache_is_kept() {
        let dir = std::env::temp_dir().join(format!("atroxabot-cached-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cached = |client: Client| {
            let engine = engine_in(&dir, client, Autonomy::Full);
            let (_control, inbox) = Control::new();
            let mut session = Session::new("a");
            session.prompt("Hello", "");
            let mut events = Vec::new();
            engine.run(&mut session, &inbox, &mut |event| events.push(event));
            assert!(matches!(events.last(), Some(AgentEvent::TurnEnded { problem: None })), "{:?}", events.last());
            assert!(
                events
                    .iter()
                    .any(|event| matches!(event, AgentEvent::ReplyEnded { usage, .. } if usage.cached_tokens == 90))
            );
            session.cached_until
        };
        // Messages through a connection that is not the Claude API one (no web tools): the request
        // asked Anthropic to cache the conversation all the same, and the reply says it read it.
        let messages = fake_provider(|_| {
            vec![
                json!({ "type": "message_start", "message": { "usage": { "input_tokens": 10, "cache_read_input_tokens": 90 } } }),
                json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "" } }),
                json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": "Hi." } }),
                json!({ "type": "content_block_stop", "index": 0 }),
                json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn" }, "usage": { "output_tokens": 5 } }),
                json!({ "type": "message_stop" }),
            ]
        });
        let now = crate::session::unix_now();
        let until = cached(Client::new(&messages, None).speaking_messages());
        assert!((now + API_CACHE_KEPT..=now + API_CACHE_KEPT + 60).contains(&until), "{until} at {now}");
        // Another API's cache is its own: how long it keeps is not known.
        let chat = fake_provider(|_| {
            let usage = json!({ "prompt_tokens": 100, "completion_tokens": 5, "prompt_tokens_details": { "cached_tokens": 90 } });
            vec![
                json!({ "choices": [{ "delta": { "content": "Hi." } }] }),
                json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }], "usage": usage }),
            ]
        });
        assert_eq!(cached(Client::new(&chat, None)), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_context_that_fills_mid_turn_is_summarised_and_the_work_goes_on() {
        let (address, requests) = recording_provider(|request| {
            let messages = request["messages"].as_array().cloned().unwrap_or_default();
            let all = serde_json::to_string(&messages).unwrap_or_default();
            if all.contains("Write a summary of it to continue from") {
                return says("Read notes.txt; it says hello.");
            }
            if all.contains("Summary of the conversation so far") {
                return says("Done.");
            }
            if messages.last().is_some_and(|message| message["role"] == "tool") {
                let message =
                    "This model's maximum context length is 9,000 tokens. However, you requested 12000 tokens.";
                return vec![
                    json!({ "status": 400, "body": { "error": { "message": message, "type": "invalid_request_error" } } }),
                ];
            }
            let call = json!({ "index": 0, "id": "r1", "function": { "name": "read", "arguments": "{\"path\":\"notes.txt\"}" } });
            vec![
                json!({ "choices": [{ "delta": { "tool_calls": [call] } }] }),
                json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }], "usage": { "prompt_tokens": 50, "completion_tokens": 5 } }),
            ]
        });
        let dir = std::env::temp_dir().join(format!("atroxabot-overflow-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("notes.txt"), "hello").unwrap();
        let engine = engine_in(&dir, Client::new(&address, None), Autonomy::Full);
        let (_control, inbox) = Control::new();
        let mut session = Session::new("a");
        session.prompt("Read the notes", "");
        let mut events = Vec::new();
        engine.run(&mut session, &inbox, &mut |event| events.push(event));
        assert!(matches!(events.last(), Some(AgentEvent::TurnEnded { problem: None })), "{:?}", events.last());
        assert!(events.contains(&AgentEvent::Window(9_000)), "the window the provider named is believed");
        assert!(events.iter().any(|event| matches!(event, AgentEvent::Summarized(text) if text.contains("hello"))));
        let kinds: Vec<&str> = session
            .entries
            .iter()
            .map(|entry| match entry {
                Entry::User { .. } => "user",
                Entry::Reply(reply) if reply.problem.is_empty() => "reply",
                Entry::Reply(_) => "failed",
                Entry::Summary { .. } => "summary",
                Entry::Note { .. } => "note",
            })
            .collect();
        assert_eq!(kinds, ["user", "reply", "summary", "reply"], "no failed reply is left behind");
        assert_eq!(session.window, 9_000);
        // What outgrew the context is summarised in plain words: asked as the turn asks, it would not fit either.
        let requests = requests.lock().unwrap();
        let summaries: Vec<&Value> =
            requests.iter().filter(|request| ends_with_user(request, "The conversation is getting long.")).collect();
        assert_eq!(summaries.len(), 1);
        assert!(summaries[0].get("tools").is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_script_is_headed_by_its_first_line() {
        assert_eq!(headline("Wait for the build"), "Wait for the build");
        assert_eq!(headline("python - <<'EOF'\r\nimport io\nEOF"), "python - <<'EOF' …");
        assert_eq!(headline("\n  cargo test  \n\n"), "cargo test");
        assert_eq!(headline(""), "");
    }

    #[test]
    fn calls_are_gated_by_autonomy() {
        let dir = std::env::temp_dir().join(format!("atroxabot-engine-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let engine = |autonomy| engine_in(&dir, Client::new("", None), autonomy);
        let call = |name: &str, arguments: &str| ToolCall {
            call_id: "c".into(),
            name: name.into(),
            arguments: arguments.into(),
        };
        let mut session = Session::new("a");
        let mut asked = 0;
        let mut run = |engine: &ApiEngine, call: &ToolCall, verdict: Option<Verdict>| {
            let (control, inbox) = Control::new();
            if let Some(verdict) = verdict {
                control.decide("c", verdict);
            }
            engine.execute(
                call,
                &[],
                &inbox,
                &mut session,
                &mut |_, event| {
                    if let AgentEvent::Permission(ask) = event {
                        asked += 1;
                        assert_eq!(ask.scope, ask.tool, "what \"always\" covers is said");
                    }
                },
                (false, &mut 0.0),
            )
        };
        let write = call("write", r#"{"path":"a.txt","content":"x"}"#);
        assert!(run(&engine(Autonomy::ReadOnly), &write, None).unwrap_err().contains("read-only"));
        assert!(
            run(&engine(Autonomy::Ask), &write, Some(Verdict::Deny(String::new()))).unwrap_err().contains("declined")
        );
        assert!(run(&engine(Autonomy::Edits), &write, None).is_ok(), "edits in its folder need no approval");
        assert!(run(&engine(Autonomy::Ask), &call("read", r#"{"path":"a.txt"}"#), None).is_ok());
        assert!(run(&engine(Autonomy::Full), &call("read", "{"), None).unwrap_err().starts_with("INVALID_JSON"));
        let shell = call("shell", r#"{"command":"echo hi"}"#);
        let asking = engine(Autonomy::Edits);
        assert!(run(&asking, &shell, Some(Verdict::AllowAlways)).unwrap().contains("hi"));
        assert!(run(&asking, &shell, None).unwrap().contains("hi"), "approved for the session");
        assert_eq!(asked, 2);

        // Calls that only look run side by side, and every result still comes in the order of the calls.
        let looking = engine(Autonomy::Ask);
        let read = call("read", r#"{"path":"a.txt"}"#);
        assert!(
            looking.looks(&read, &[]).is_some() && looking.looks(&call("search", r#"{"pattern":"x"}"#), &[]).is_some()
        );
        assert!(looking.looks(&write, &[]).is_none() && looking.looks(&shell, &[]).is_none());
        assert!(looking.looks(&call("read", r#"{"path":"../b.txt"}"#), &[]).is_none(), "outside its folder: asked");
        assert!(looking.looks(&call("read", "{"), &[]).is_none());
        let numbered = |id: &str, name: &str, arguments: &str| ToolCall { call_id: id.into(), ..call(name, arguments) };
        let calls = [
            numbered("1", "read", r#"{"path":"a.txt"}"#),
            numbered("2", "search", r#"{"pattern":"x"}"#),
            numbered("3", "read", r#"{"path":"missing.txt"}"#),
            numbered("4", "write", r#"{"path":"a.txt","content":"y"}"#),
            numbered("5", "read", r#"{"path":"a.txt"}"#),
        ];
        let (_control, inbox) = Control::new();
        let mut results = Vec::new();
        let mut collect = |_: &mut Session, event| {
            if let AgentEvent::ToolResult { id, output, is_error } = event {
                results.push((id, output, is_error));
            }
        };
        engine(Autonomy::Edits).run_calls(&calls, &[], &[], &inbox, &mut session, &mut collect, (false, &mut 0.0));
        let ids: Vec<&str> = results.iter().map(|(id, ..)| id.as_str()).collect();
        assert_eq!(ids, ["1", "2", "3", "4", "5"]);
        assert!(results[0].1.contains("1  x") && results[1].1.contains("1: x") && results[2].2);
        assert!(results[4].1.contains("1  y"), "a read after a write sees what was written");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
