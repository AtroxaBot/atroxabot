//! Turns one line of the binary's stream-json output into an [`Event`].
//!
//! Nothing here trusts the input: missing or mistyped fields fall back to empty values, unknown messages pass
//! through as [`Event::Other`], and `serde_json` bounds the nesting depth.

use atroxabot_cli::preview;
use serde_json::Value;

use crate::{
    Account, BackgroundTask, Block, ContextCategory, ContextDetail, ContextUsage, Elicitation, Event, Info, Init,
    McpServerStatus, ModelInfo, ModelUsage, PermissionRequest, PlanLimits, PlanUsage, RateLimit, RateWindow,
    SlashCommand, Task, TaskState, TurnResult, Usage,
};

/// How a control request of ours that failed is reported: [`Event::Error`] with this before its id.
const REFUSED: &str = "control request ";

/// Whether an [`Event::Error`] says a control request of ours failed.
pub(crate) fn is_refusal(error: &str) -> bool {
    error.starts_with(REFUSED)
}

/// The control request of ours that a line of output answers and, when the binary refused it, why. `None`
/// for any other line.
pub(crate) fn answer(line: &str) -> Option<(String, Option<String>)> {
    let line = line.trim();
    if !line.starts_with('{') || !line.contains("control_response") {
        return None;
    }
    let data: Value = serde_json::from_str(line).ok()?;
    if text(&data, "type") != "control_response" {
        return None;
    }
    let response = field(&data, "response");
    let refused = field(response, "subtype").as_str() == Some("error");
    let why = refused.then(|| opt_text(response, "error").unwrap_or_else(|| "unknown error".into()));
    Some((text(response, "request_id"), why))
}

/// What a line of output amounts to.
#[derive(Debug, PartialEq)]
pub(crate) enum Parsed {
    /// Something for the caller (a permission request also needs the session's bookkeeping).
    Event(Event),
    /// A message of MCP to a server that runs in this process ([`crate::HostTools`]).
    Host {
        /// The control request it came in.
        request_id: String,
        /// The server it is for.
        server: String,
        /// The message.
        message: Value,
    },
    /// A control request this crate does not serve (hooks, ...); it must be refused so the
    /// binary does not wait for an answer.
    Unsupported {
        /// The request to refuse.
        request_id: String,
        /// What it asked for.
        subtype: String,
    },
    /// Nothing to report: a blank or non-JSON line, a bare acknowledgement of a control request, an empty
    /// prompt suggestion.
    Nothing,
}

static NULL: Value = Value::Null;

impl Init {
    /// Plugins that did not load, as `(plugin, why)`: its `plugin_errors`, which the binary leaves out when
    /// all of them loaded.
    #[must_use]
    pub fn plugin_errors(&self) -> Vec<(String, String)> {
        field(&self.raw, "plugin_errors")
            .as_array()
            .map(|errors| {
                errors
                    .iter()
                    .map(|error| (text(error, "plugin"), text(error, "message")))
                    .filter(|(plugin, why)| !plugin.is_empty() || !why.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    }
}

pub(crate) fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.get(key).unwrap_or(&NULL)
}

pub(crate) fn opt_text(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

pub(crate) fn text(value: &Value, key: &str) -> String {
    opt_text(value, key).unwrap_or_default()
}

fn number(value: &Value, key: &str) -> u64 {
    field(value, key).as_u64().unwrap_or(0)
}

fn flag(value: &Value, key: &str) -> bool {
    field(value, key).as_bool().unwrap_or(false)
}

/// Moves `key` out of `value`, leaving `null`.
fn take(value: &mut Value, key: &str) -> Value {
    value.get_mut(key).map(Value::take).unwrap_or_default()
}

/// Parses one line of the binary's standard output.
pub(crate) fn parse_line(line: &str) -> Parsed {
    let line = line.trim();
    // Some builds print debug text on stdout; like the SDK, only lines that look like JSON objects count.
    if !line.starts_with('{') {
        return Parsed::Nothing;
    }
    let mut data: Value = match serde_json::from_str(line) {
        Ok(data) => data,
        Err(error) => return Parsed::Event(Event::Error(format!("unparseable line ({error}): {}", preview(line)))),
    };
    let kind = text(&data, "type");
    let parent_tool_use_id = opt_text(&data, "parent_tool_use_id");
    Parsed::Event(match kind.as_str() {
        "system" => return system(data),
        "stream_event" => stream_event(data, parent_tool_use_id),
        "assistant" => {
            let error = opt_text(&data, "error");
            let mut message = take(&mut data, "message");
            Event::Assistant {
                id: text(&message, "id"),
                uuid: text(&data, "uuid"),
                model: text(&message, "model"),
                usage: usage(field(&message, "usage")),
                blocks: blocks(take(&mut message, "content")),
                parent_tool_use_id,
                error,
            }
        }
        "user" => Event::User {
            uuid: text(&data, "uuid"),
            replay: flag(&data, "isReplay"),
            blocks: blocks(take(&mut take(&mut data, "message"), "content")),
            parent_tool_use_id,
        },
        "result" => Event::Result(TurnResult {
            subtype: text(&data, "subtype"),
            is_error: flag(&data, "is_error"),
            result: opt_text(&data, "result"),
            session_id: text(&data, "session_id"),
            total_cost_usd: field(&data, "total_cost_usd").as_f64(),
            usage: usage(field(&data, "usage")),
            context_window: field(&data, "modelUsage")
                .as_object()
                .and_then(|models| models.values().map(|model| number(model, "contextWindow")).max())
                .unwrap_or(0),
            model_usage: model_usage(field(&data, "modelUsage")),
            queued_turn_count: number(&data, "queued_turn_count"),
        }),
        "control_request" => return control_request(&data),
        "control_response" => {
            let response = field(&data, "response");
            if field(response, "subtype").as_str() != Some("error") {
                return control_answer(data);
            }
            Event::Error(format!(
                "{REFUSED}{} failed: {}",
                text(response, "request_id"),
                opt_text(response, "error").unwrap_or_else(|| "unknown error".into())
            ))
        }
        "control_cancel_request" => Event::PermissionCancelled { request_id: text(&data, "request_id") },
        "rate_limit_event" => Event::RateLimit(rate_limit(field(&data, "rate_limit_info"))),
        // An empty guess is no guess.
        "prompt_suggestion" => match opt_text(&data, "suggestion").filter(|text| !text.trim().is_empty()) {
            Some(text) => Event::PromptSuggestion(text),
            None => return Parsed::Nothing,
        },
        _ => Event::Other { subtype: text(&data, "subtype"), kind, raw: data },
    })
}

/// A successful `control_response`: an answer this crate models becomes its event, any other answer that says
/// something passes through as [`Event::Other`], and a bare acknowledgement is nothing.
fn control_answer(data: Value) -> Parsed {
    let answer = field(field(&data, "response"), "response");
    // Only the answer to `initialize` lists models, only that to `mcp_status` servers, only that to
    // `get_context_usage` categories, only that to `get_usage` the plan's limits.
    let event = if answer.get("models").is_some() {
        Event::Ready(info(answer))
    } else if let Some(servers) = answer.get("mcpServers").and_then(Value::as_array) {
        Event::McpStatus(servers.iter().filter_map(mcp_server).collect())
    } else if let Some(categories) = answer.get("categories").and_then(Value::as_array) {
        Event::ContextUsage(ContextUsage {
            categories: categories.iter().take(64).filter_map(context_category).collect(),
            details: context_details(answer),
        })
    } else if answer.get("rate_limits_available").is_some() || answer.get("rate_limits").is_some() {
        Event::PlanUsage(plan_usage(answer))
    } else if answer.as_object().is_some_and(|fields| !fields.is_empty()) {
        Event::Other { kind: "control_response".into(), subtype: "success".into(), raw: data }
    } else {
        return Parsed::Nothing;
    };
    Parsed::Event(event)
}

/// The windows of the whole plan an answer to `get_usage` can name, as the Agent SDK's types list them.
const PLAN_WINDOWS: [&str; 5] =
    ["five_hour", "seven_day", "seven_day_opus", "seven_day_sonnet", "seven_day_oauth_apps"];

/// The answer to `get_usage`.
fn plan_usage(answer: &Value) -> PlanUsage {
    let limits = field(answer, "rate_limits");
    PlanUsage {
        subscription: text(answer, "subscription_type"),
        available: field(answer, "rate_limits_available").as_bool().unwrap_or(limits.is_object()),
        limits: limits.is_object().then(|| PlanLimits {
            windows: PLAN_WINDOWS.iter().filter_map(|name| usage_window(name, field(limits, name))).collect(),
            models: field(limits, "model_scoped").as_array().map(|models| {
                let named = |model: &Value| usage_window(&text(model, "display_name"), model);
                models.iter().take(16).filter_map(named).collect()
            }),
        }),
    }
}

/// A window of the answer to `get_usage`, which says how much of it is used in percent and when it resets as
/// an ISO 8601 time. `None` without a name or a number.
fn usage_window(name: &str, window: &Value) -> Option<RateWindow> {
    let name: String = name.trim().chars().take(40).collect();
    let used = field(window, "utilization").as_f64().filter(|used| used.is_finite())?;
    (!name.is_empty()).then(|| RateWindow {
        name,
        utilization: (used / 100.0).clamp(0.0, 1.0),
        resets_at: field(window, "resets_at").as_str().and_then(unix_time).unwrap_or(0),
        status: String::new(),
    })
}

/// The Unix seconds of an ISO 8601 time such as `2026-11-12T19:09:59.569441+00:00` (a fraction of a second is
/// dropped); `None` for anything else, a time without its offset, or one before 1970.
fn unix_time(time: &str) -> Option<u64> {
    let time = time.trim();
    let at = |index: usize| time.as_bytes().get(index).copied();
    let digits = |range: std::ops::Range<usize>| -> Option<i64> {
        let part = time.get(range)?;
        if part.bytes().all(|byte| byte.is_ascii_digit()) { part.parse().ok() } else { None }
    };
    let separated = at(4) == Some(b'-')
        && at(7) == Some(b'-')
        && matches!(at(10), Some(b'T' | b't' | b' '))
        && at(13) == Some(b':')
        && at(16) == Some(b':');
    if !separated {
        return None;
    }
    let (year, month, day) = (digits(0..4)?, digits(5..7)?, digits(8..10)?);
    let (hour, minute, second) = (digits(11..13)?, digits(14..16)?, digits(17..19)?);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let month_days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if !(1..=12).contains(&month) || !(1..=month_days).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let mut zone = time.get(19..)?;
    if let Some(fraction) = zone.strip_prefix('.') {
        let end = fraction.find(|c: char| !c.is_ascii_digit()).unwrap_or(fraction.len());
        if end == 0 {
            return None;
        }
        zone = &fraction[end..];
    }
    let offset = match zone.as_bytes().first() {
        Some(b'Z' | b'z') if zone.len() == 1 => 0,
        Some(&sign @ (b'+' | b'-')) => {
            let hhmm = &zone[1..];
            let (hours, minutes) = match hhmm.len() {
                5 if hhmm.as_bytes()[2] == b':' => (hhmm.get(0..2)?, hhmm.get(3..5)?),
                4 => (hhmm.get(0..2)?, hhmm.get(2..4)?),
                2 => (hhmm, "00"),
                _ => return None,
            };
            let number =
                |part: &str| part.bytes().all(|byte| byte.is_ascii_digit()).then(|| part.parse::<i64>().ok())?;
            let (hours, minutes) = (number(hours).filter(|h| *h <= 23)?, number(minutes).filter(|m| *m <= 59)?);
            let seconds = hours * 3600 + minutes * 60;
            if sign == b'-' { -seconds } else { seconds }
        }
        _ => return None,
    };
    // Days since 1970-01-01, by Howard Hinnant's `days_from_civil`.
    let shifted = if month <= 2 { year - 1 } else { year };
    let era = shifted.div_euclid(400);
    let of_era = shifted - era * 400;
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    u64::try_from(days * 86_400 + hour * 3600 + minute * 60 + second - offset).ok()
}

/// One kind of thing the context holds, of the answer to `get_context_usage`; `None` without a name.
fn context_category(category: &Value) -> Option<ContextCategory> {
    let name = text(category, "name");
    if name.is_empty() {
        return None;
    }
    Some(ContextCategory {
        id: text(category, "id"),
        name,
        tokens: number(category, "tokens"),
        kind: text(category, "kind"),
    })
}

/// Most details of one kind kept of an answer to `get_context_usage`.
const MOST_DETAILS: usize = 512;

/// What the categories of an answer to `get_context_usage` are made of, where it says: the skills it
/// lists, the memory files, the MCP tools that are loaded (by their server), and the kinds of messages.
/// What takes nothing, or has no name, is left out.
fn context_details(answer: &Value) -> Vec<ContextDetail> {
    fn list(value: &Value) -> impl Iterator<Item = &Value> {
        value.as_array().map(Vec::as_slice).unwrap_or_default().iter().take(MOST_DETAILS)
    }
    let detail = |category: &str, name: String, tokens: u64| {
        (!name.is_empty() && tokens > 0).then(|| ContextDetail { category: category.to_owned(), name, tokens })
    };
    let mut details = Vec::new();
    let skills = list(field(field(answer, "skills"), "skillFrontmatter"));
    // A skill is listed even where its line takes next to nothing: its name is what is asked for.
    details.extend(skills.filter_map(|skill| detail("skills", text(skill, "name"), number(skill, "tokens").max(1))));
    let files = list(field(answer, "memoryFiles"));
    details.extend(files.filter_map(|file| detail("memory_files", text(file, "path"), number(file, "tokens"))));
    let loaded = list(field(answer, "mcpTools")).filter(|tool| field(tool, "isLoaded").as_bool() != Some(false));
    details.extend(loaded.filter_map(|tool| detail("mcp_tools", text(tool, "serverName"), number(tool, "tokens"))));
    let messages = field(answer, "messageBreakdown");
    let kinds = [
        ("tool_calls", "toolCallTokens"),
        ("tool_results", "toolResultTokens"),
        ("attachments", "attachmentTokens"),
        ("assistant", "assistantMessageTokens"),
        ("user", "userMessageTokens"),
    ];
    details
        .extend(kinds.iter().filter_map(|(kind, key)| detail("messages", (*kind).to_owned(), number(messages, key))));
    details
}

/// One server of the answer to `mcp_status`; `None` without a name.
fn mcp_server(server: &Value) -> Option<McpServerStatus> {
    let name = text(server, "name");
    if name.is_empty() {
        return None;
    }
    Some(McpServerStatus {
        name,
        status: text(server, "status"),
        source: opt_text(server, "source").unwrap_or_else(|| text(server, "scope")),
        error: text(server, "error"),
        tools: field(server, "tools").as_array().map_or(0, Vec::len),
    })
}

/// What the answer to `initialize` says, as far as this crate models it.
fn info(answer: &Value) -> Info {
    let models = answer.get("models").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let models = models
        .iter()
        .take(256)
        .map(|model| ModelInfo {
            value: text(model, "value"),
            resolved: text(model, "resolvedModel"),
            display_name: text(model, "displayName"),
            description: text(model, "description"),
            efforts: strings(field(model, "supportedEffortLevels")),
        })
        .filter(|model| !model.value.is_empty())
        .collect();
    let account = field(answer, "account");
    Info {
        models,
        account: Account { email: text(account, "email"), subscription: text(account, "subscriptionType") },
        version: text(answer, "claude_code_version"),
        commands: commands(field(answer, "commands")),
    }
}

/// A list of slash commands, as `initialize` and `commands_changed` give it; one without a name is left out.
fn commands(list: &Value) -> Vec<SlashCommand> {
    list.as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .take(1024)
        .map(|command| SlashCommand { name: text(command, "name"), description: text(command, "description") })
        .filter(|command| !command.name.is_empty())
        .collect()
}

fn system(data: Value) -> Parsed {
    let subtype = text(&data, "subtype");
    Parsed::Event(match subtype.as_str() {
        "init" => Event::Init(Init {
            session_id: text(&data, "session_id"),
            model: text(&data, "model"),
            cwd: text(&data, "cwd"),
            tools: strings(field(&data, "tools")),
            mcp_servers: field(&data, "mcp_servers")
                .as_array()
                .map(|servers| servers.iter().map(|server| (text(server, "name"), text(server, "status"))).collect())
                .unwrap_or_default(),
            permission_mode: text(&data, "permissionMode"),
            api_key_source: text(&data, "apiKeySource"),
            claude_code_version: text(&data, "claude_code_version"),
            raw: data,
        }),
        "api_retry" => {
            let error = text(&data, "error");
            Event::Retry {
                attempt: number(&data, "attempt"),
                max_retries: number(&data, "max_retries"),
                delay_ms: number(&data, "retry_delay_ms"),
                error: match field(&data, "error_status").as_u64() {
                    Some(status) if error.is_empty() => format!("HTTP {status}"),
                    Some(status) => format!("{error} (HTTP {status})"),
                    None => error,
                },
            }
        }
        "status" => Event::Status(opt_text(&data, "status")),
        "compact_boundary" => {
            let metadata = field(&data, "compact_metadata");
            Event::Compacted {
                pre_tokens: number(metadata, "pre_tokens"),
                post_tokens: number(metadata, "post_tokens"),
            }
        }
        "task_started" | "task_progress" | "task_notification" => {
            let usage = field(&data, "usage");
            let state = match (subtype.as_str(), field(&data, "status").as_str()) {
                ("task_started", _) => TaskState::Started,
                ("task_progress", _) => TaskState::Running,
                (_, Some("failed")) => TaskState::Failed,
                (_, Some("stopped")) => TaskState::Stopped,
                _ => TaskState::Completed,
            };
            Event::Task(Task {
                tool_use_id: text(&data, "tool_use_id"),
                task_id: text(&data, "task_id"),
                state,
                description: text(&data, "description"),
                task_type: text(&data, "task_type"),
                owned_by_subagent: flag(&data, "owned_by_subagent"),
                tool_uses: number(usage, "tool_uses"),
                total_tokens: number(usage, "total_tokens"),
                duration_ms: number(usage, "duration_ms"),
                summary: text(&data, "summary"),
            })
        }
        "background_tasks_changed" => {
            let tasks = field(&data, "tasks").as_array().map(Vec::as_slice).unwrap_or_default();
            let task = |entry: &Value| BackgroundTask {
                task_id: text(entry, "task_id"),
                task_type: text(entry, "task_type"),
                description: text(entry, "description"),
                ambient: flag(entry, "ambient"),
            };
            // An entry that names no task can be told apart from no other: it is of no use.
            Event::BackgroundTasks(tasks.iter().map(task).filter(|task| !task.task_id.is_empty()).collect())
        }
        // Sent to a host that set CLAUDE_CODE_SDK_READS_SESSION_STATE, as this crate does.
        "session_state_changed" => Event::SessionState(text(&data, "state")),
        "model_refusal_fallback" => Event::RefusalFallback {
            original_model: text(&data, "original_model"),
            fallback_model: text(&data, "fallback_model"),
            // Older builds say no scope: their fallbacks are all the session's.
            whole_session: field(&data, "scope").as_str() != Some("local"),
        },
        "model_refusal_no_fallback" => Event::Refused { model: text(&data, "original_model") },
        "permission_denied" => Event::PermissionDenied {
            tool_use_id: text(&data, "tool_use_id"),
            tool_name: text(&data, "tool_name"),
            reason: opt_text(&data, "decision_reason").filter(|reason| !reason.trim().is_empty()),
        },
        "commands_changed" => Event::Commands(commands(field(&data, "commands"))),
        "session_writes_lost" => Event::WritesLost {
            error_code: text(&data, "error_code"),
            transcript: field(&data, "lost")
                .as_array()
                .is_some_and(|lost| lost.iter().any(|what| what.as_str() == Some("transcript"))),
        },
        _ => Event::Other { kind: "system".into(), subtype, raw: data },
    })
}

fn stream_event(data: Value, parent_tool_use_id: Option<String>) -> Event {
    let event = field(&data, "event");
    match field(event, "type").as_str() {
        Some("message_start") => {
            let message = field(event, "message");
            return Event::MessageStart {
                id: text(message, "id"),
                model: text(message, "model"),
                usage: usage(field(message, "usage")),
                parent_tool_use_id,
            };
        }
        Some("message_delta") => {
            return Event::MessageDelta { usage: usage(field(event, "usage")), parent_tool_use_id };
        }
        Some("content_block_start") if field(field(event, "content_block"), "type").as_str() == Some("thinking") => {
            return Event::ThinkingStarted { parent_tool_use_id };
        }
        _ => {}
    }
    let delta = field(event, "delta");
    match field(delta, "type").as_str() {
        Some("text_delta") => Event::TextDelta { text: text(delta, "text"), parent_tool_use_id },
        Some("thinking_delta") => Event::ThinkingDelta { text: text(delta, "thinking"), parent_tool_use_id },
        _ => Event::Other { kind: "stream_event".into(), subtype: text(event, "type"), raw: data },
    }
}

fn control_request(data: &Value) -> Parsed {
    let request_id = text(data, "request_id");
    let request = field(data, "request");
    let subtype = text(request, "subtype");
    if subtype == "elicitation" {
        let order = strings(field(request, "property_order")).into_iter().take(64).collect();
        let url = opt_text(request, "url").filter(|_| field(request, "mode").as_str() == Some("url"));
        return Parsed::Event(Event::Elicitation(Elicitation {
            request_id,
            server: text(request, "mcp_server_name"),
            message: text(request, "message"),
            schema: if url.is_some() { Value::Null } else { field(request, "requested_schema").clone() },
            url,
            order,
        }));
    }
    if subtype == "mcp_message" {
        let (server, message) = (text(request, "server_name"), field(request, "message").clone());
        return Parsed::Host { request_id, server, message };
    }
    if subtype != "can_use_tool" {
        return Parsed::Unsupported { request_id, subtype };
    }
    Parsed::Event(Event::Permission(PermissionRequest {
        request_id,
        tool_name: text(request, "tool_name"),
        input: field(request, "input").clone(),
        tool_use_id: opt_text(request, "tool_use_id"),
        title: opt_text(request, "title"),
        display_name: opt_text(request, "display_name"),
        description: opt_text(request, "description"),
        decision_reason: opt_text(request, "decision_reason"),
        suggestions: field(request, "permission_suggestions").as_array().cloned().unwrap_or_default(),
    }))
}

/// A `rate_limit_info` object.
fn rate_limit(info: &Value) -> RateLimit {
    let windows = field(info, "unifiedWindows").as_object();
    RateLimit {
        status: text(info, "status"),
        kind: text(info, "rateLimitType"),
        resets_at: number(info, "resetsAt"),
        windows: windows
            .into_iter()
            .flatten()
            .take(16)
            .filter_map(|(name, window)| {
                let status = text(window, "status");
                // A window that says no number is full when it is the one that refused, and unknown otherwise:
                // then it is left out, so that what was known of it stands.
                let used = field(window, "utilization").as_f64().or_else(|| (status == "rejected").then_some(1.0))?;
                Some(RateWindow {
                    name: name.clone(),
                    utilization: used.clamp(0.0, 1.0),
                    resets_at: number(window, "resetsAt"),
                    status,
                })
            })
            .collect(),
    }
}

fn usage(value: &Value) -> Usage {
    let written = field(value, "cache_creation");
    let cache_ttl = if number(written, "ephemeral_1h_input_tokens") > 0 {
        3600
    } else if number(written, "ephemeral_5m_input_tokens") > 0 {
        300
    } else {
        0
    };
    Usage {
        input_tokens: number(value, "input_tokens"),
        output_tokens: number(value, "output_tokens"),
        cache_read_input_tokens: number(value, "cache_read_input_tokens"),
        cache_creation_input_tokens: number(value, "cache_creation_input_tokens"),
        cache_ttl,
    }
}

/// Most models a `result` is read the counts of: far more than a session thinks with.
const MOST_MODELS: usize = 64;

/// What each model used so far, from a `result`'s `modelUsage`, by the models' names. What is no
/// object is skipped, and a count that is no number is none.
fn model_usage(value: &Value) -> Vec<ModelUsage> {
    let Some(models) = value.as_object() else { return Vec::new() };
    let counted = models.iter().filter(|(_, counts)| counts.is_object()).take(MOST_MODELS);
    let mut used: Vec<ModelUsage> = counted
        .map(|(model, counts)| ModelUsage {
            model: model.clone(),
            input_tokens: number(counts, "inputTokens"),
            output_tokens: number(counts, "outputTokens"),
            cache_read_input_tokens: number(counts, "cacheReadInputTokens"),
            cache_creation_input_tokens: number(counts, "cacheCreationInputTokens"),
            cost_usd: field(counts, "costUSD").as_f64().filter(|cost| cost.is_finite() && *cost > 0.0).unwrap_or(0.0),
        })
        .collect();
    used.sort_by(|a, b| a.model.cmp(&b.model));
    used
}

/// The strings of an array; anything else is skipped.
fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| items.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default()
}

/// A message's `content`: plain text or a list of blocks.
fn blocks(content: Value) -> Vec<Block> {
    match content {
        Value::String(text) => vec![Block::Text(text)],
        Value::Array(items) => items.into_iter().map(block).collect(),
        _ => Vec::new(),
    }
}

fn block(mut item: Value) -> Block {
    let kind = text(&item, "type");
    match kind.as_str() {
        "text" => Block::Text(text(&item, "text")),
        "thinking" => Block::Thinking(text(&item, "thinking")),
        "tool_use" => {
            Block::ToolUse { id: text(&item, "id"), name: text(&item, "name"), input: take(&mut item, "input") }
        }
        "tool_result" => Block::ToolResult {
            tool_use_id: text(&item, "tool_use_id"),
            content: flatten(field(&item, "content")),
            is_error: flag(&item, "is_error"),
        },
        _ => Block::Other(item),
    }
}

/// A tool result's content as text: a string as is, a block list as its text parts joined by newlines, with
/// `[type]` standing in for parts that are not text (images, ...).
fn flatten(content: &Value) -> String {
    match content {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .map(|part| match (part.as_str(), opt_text(part, "text")) {
                (Some(text), _) => text.to_owned(),
                (None, Some(text)) => text,
                (None, None) => format!("[{}]", opt_text(part, "type").unwrap_or_else(|| "content".into())),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn event(line: &str) -> Event {
        match parse_line(line) {
            Parsed::Event(event) => event,
            other => panic!("expected an event, got {other:?}"),
        }
    }

    #[test]
    fn refusals_denials_commands_and_lost_writes() {
        let fallback = r#"{"type":"system","subtype":"model_refusal_fallback","trigger":"refusal","direction":"retry",
            "original_model":"claude-opus-5-5","fallback_model":"claude-opus-4-8","request_id":null,"content":"x"}"#;
        let swapped = Event::RefusalFallback {
            original_model: "claude-opus-5-5".into(),
            fallback_model: "claude-opus-4-8".into(),
            whole_session: true,
        };
        assert_eq!(event(&fallback.replace('\n', "")), swapped, "older builds say no scope: the session's");
        let local = fallback.replace(r#""direction":"retry","#, r#""direction":"retry","scope":"local","#);
        assert!(matches!(event(&local.replace('\n', "")), Event::RefusalFallback { whole_session: false, .. }));
        let refused = r#"{"type":"system","subtype":"model_refusal_no_fallback","original_model":"claude-opus-5-5"}"#;
        assert_eq!(event(refused), Event::Refused { model: "claude-opus-5-5".into() });

        let denied = r#"{"type":"system","subtype":"permission_denied","tool_name":"Bash","tool_use_id":"toolu_1",
            "decision_reason_type":"classifier","decision_reason":"Deletes files","message":"no"}"#;
        assert_eq!(
            event(&denied.replace('\n', "")),
            Event::PermissionDenied {
                tool_use_id: "toolu_1".into(),
                tool_name: "Bash".into(),
                reason: Some("Deletes files".into())
            }
        );

        let changed = r#"{"type":"system","subtype":"commands_changed","commands":[
            {"name":"review","description":"Review the diff","argumentHint":"<pr>"},{"description":"no name"},7]}"#;
        let Event::Commands(commands) = event(&changed.replace('\n', "")) else { panic!("commands") };
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].name, "review");

        let lost = r#"{"type":"system","subtype":"session_writes_lost","error_code":"ENOSPC","lost":["global_config","transcript"]}"#;
        assert_eq!(event(lost), Event::WritesLost { error_code: "ENOSPC".into(), transcript: true });
        let config =
            r#"{"type":"system","subtype":"session_writes_lost","error_code":"EDQUOT","lost":["global_config"]}"#;
        assert_eq!(event(config), Event::WritesLost { error_code: "EDQUOT".into(), transcript: false });
    }

    #[test]
    fn an_mcp_servers_question_is_a_form_or_a_page() {
        let form = r#"{"type":"control_request","request_id":"e1","request":{"subtype":"elicitation",
            "mcp_server_name":"github","message":"Which repository?","mode":"form",
            "requested_schema":{"type":"object","properties":{"repo":{"type":"string"}}},"property_order":["repo"]}}"#;
        let Event::Elicitation(asked) = event(&form.replace('\n', "")) else { panic!("a form") };
        assert_eq!(
            (asked.request_id.as_str(), asked.server.as_str(), asked.message.as_str()),
            ("e1", "github", "Which repository?")
        );
        assert_eq!((asked.url, asked.order), (None, vec!["repo".to_owned()]));
        assert_eq!(asked.schema["properties"]["repo"]["type"], "string");

        let page = r#"{"type":"control_request","request_id":"e2","request":{"subtype":"elicitation",
            "mcp_server_name":"linear","message":"Sign in","mode":"url","url":"https://linear.app/auth"}}"#;
        let Event::Elicitation(asked) = event(&page.replace('\n', "")) else { panic!("a page") };
        assert_eq!((asked.url.as_deref(), asked.schema.is_null()), (Some("https://linear.app/auth"), true));
        // A link without the page mode is no page to open.
        let stray = page.replace(r#""mode":"url","#, "");
        let Event::Elicitation(asked) = event(&stray.replace('\n', "")) else { panic!("a form") };
        assert_eq!(asked.url, None);
    }

    #[test]
    fn init() {
        let line = r#"{"type":"system","subtype":"init","cwd":"C:\\work","session_id":"s1","tools":["Bash","Read",7],
            "mcp_servers":[{"name":"docs","status":"connected"},{"name":"x"},"junk"],"model":"claude-opus-5-5",
            "permissionMode":"default","apiKeySource":"none","claude_code_version":"2.1.322","slash_commands":[]}"#
            .replace('\n', " ");
        let Event::Init(init) = event(&line) else { panic!("not init") };
        assert_eq!(init.session_id, "s1");
        assert_eq!(init.model, "claude-opus-5-5");
        assert_eq!(init.cwd, "C:\\work");
        assert_eq!(init.tools, ["Bash", "Read"]);
        let servers =
            [("docs".to_owned(), "connected".to_owned()), ("x".to_owned(), String::new()), Default::default()];
        assert_eq!(init.mcp_servers, servers);
        assert_eq!(init.permission_mode, "default");
        assert_eq!(init.api_key_source, "none");
        assert_eq!(init.claude_code_version, "2.1.322");
        assert_eq!(init.raw["slash_commands"], json!([]));
    }

    #[test]
    fn limits_tasks_and_compaction() {
        let limits = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":1794333000,
            "rateLimitType":"five_hour","unifiedWindows":{"five_hour":{"utilization":0.1,"resetsAt":1794333000,
            "status":"allowed"},"seven_day":{"utilization":0.58,"resetsAt":1794326400,"status":"allowed"},"odd":7}}}"#;
        let Event::RateLimit(limits) = event(&limits.replace('\n', " ")) else { panic!("not limits") };
        assert_eq!(
            (limits.status.as_str(), limits.kind.as_str(), limits.resets_at),
            ("allowed", "five_hour", 1_794_333_000)
        );
        let windows: Vec<(&str, f64)> = limits.windows.iter().map(|w| (w.name.as_str(), w.utilization)).collect();
        assert_eq!(windows, [("five_hour", 0.1), ("seven_day", 0.58)], "what is no window is left out");
        assert_eq!(event(r#"{"type":"rate_limit_event"}"#), Event::RateLimit(RateLimit::default()));
        // As Claude Code 2.1.322 sends it, a moment after the turn's result.
        let guess =
            r#"{"type":"prompt_suggestion","suggestion":"Show me a full example program","uuid":"u","session_id":"s"}"#;
        assert_eq!(event(guess), Event::PromptSuggestion("Show me a full example program".into()));
        for nothing in
            [r#"{"type":"prompt_suggestion","suggestion":"  "}"#, r#"{"type":"prompt_suggestion","suggestion":7}"#]
        {
            assert!(matches!(parse_line(nothing), Parsed::Nothing), "{nothing}");
        }
        // A window without a number: full when it refused, left out (what was known stands) otherwise.
        let refused = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":9,
            "rateLimitType":"five_hour","unifiedWindows":{"five_hour":{"status":"rejected","resetsAt":9},
            "seven_day":{"status":"allowed"}}}}"#;
        let Event::RateLimit(limits) = event(&refused.replace('\n', " ")) else { panic!("not limits") };
        let windows: Vec<(&str, f64)> = limits.windows.iter().map(|w| (w.name.as_str(), w.utilization)).collect();
        assert_eq!(windows, [("five_hour", 1.0)]);

        let progress = r#"{"type":"system","subtype":"task_progress","tool_use_id":"toolu_1","description":"Finding *",
            "subagent_type":"general-purpose","usage":{"total_tokens":26674,"tool_uses":1,"duration_ms":2350},
            "last_tool_name":"Glob"}"#;
        let Event::Task(task) = event(&progress.replace('\n', " ")) else { panic!("not a task") };
        assert_eq!(
            (task.tool_use_id.as_str(), task.state, task.description.as_str()),
            ("toolu_1", TaskState::Running, "Finding *")
        );
        assert_eq!((task.tool_uses, task.total_tokens, task.duration_ms), (1, 26_674, 2_350));
        let ended = |status: &str| {
            let line = format!(
                r#"{{"type":"system","subtype":"task_notification","tool_use_id":"t","status":"{status}","summary":"done"}}"#
            );
            match event(&line) {
                Event::Task(task) => (task.state, task.summary),
                other => panic!("not a task: {other:?}"),
            }
        };
        assert_eq!(ended("completed"), (TaskState::Completed, "done".into()));
        assert_eq!((ended("failed").0, ended("stopped").0), (TaskState::Failed, TaskState::Stopped));
        assert!(matches!(
            event(r#"{"type":"system","subtype":"task_started","tool_use_id":"t"}"#),
            Event::Task(Task { state: TaskState::Started, .. })
        ));
        // What runs in the background, whole each time: the entries that name no task are left out.
        let level = r#"{"type":"system","subtype":"background_tasks_changed","tasks":[
            {"task_id":"a1","run_id":"r1","task_type":"local_agent","subagent_type":"general-purpose","description":"Billing helper"},
            {"task_id":"b2","task_type":"local_bash","description":"pnpm test","ambient":true},
            {"task_type":"local_bash","description":"no id"}],"uuid":"u","session_id":"s"}"#;
        let helper = BackgroundTask {
            task_id: "a1".into(),
            task_type: "local_agent".into(),
            description: "Billing helper".into(),
            ambient: false,
        };
        let watcher = BackgroundTask {
            task_id: "b2".into(),
            task_type: "local_bash".into(),
            description: "pnpm test".into(),
            ambient: true,
        };
        assert_eq!(event(&level.replace('\n', " ")), Event::BackgroundTasks(vec![helper, watcher]));
        for none in [
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#,
            r#"{"type":"system","subtype":"background_tasks_changed"}"#,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":{"a":1}}"#,
        ] {
            assert_eq!(event(none), Event::BackgroundTasks(Vec::new()), "{none}");
        }

        assert_eq!(
            event(r#"{"type":"system","subtype":"status","status":"compacting"}"#),
            Event::Status(Some("compacting".into()))
        );
        assert_eq!(event(r#"{"type":"system","subtype":"status","status":null}"#), Event::Status(None));
        let boundary = r#"{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"manual","pre_tokens":39577,"post_tokens":11092}}"#;
        assert_eq!(event(boundary), Event::Compacted { pre_tokens: 39_577, post_tokens: 11_092 });

        let result = r#"{"type":"result","subtype":"success","modelUsage":{"a":{"contextWindow":200000},"b":{"contextWindow":1000000},"c":{}}}"#;
        assert!(matches!(event(result), Event::Result(TurnResult { context_window: 1_000_000, .. })));
        let answer = serde_json::json!({"models": [], "commands": [
            {"name": "compact", "description": "Summarise", "argumentHint": "<focus>"}, {"description": "nameless"}, 7]});
        let info = info(&answer);
        assert_eq!(info.commands.len(), 1);
        assert_eq!(info.commands[0].name, "compact");
    }

    #[test]
    fn init_with_nothing_in_it() {
        let Event::Init(init) = event(r#"{"type":"system","subtype":"init","tools":"all","mcp_servers":{}}"#) else {
            panic!("not init")
        };
        assert_eq!(init.session_id, "");
        assert!(init.tools.is_empty());
        assert!(init.mcp_servers.is_empty());
        assert!(init.plugin_errors().is_empty());
    }

    #[test]
    fn plugins_that_did_not_load() {
        let line =
            r#"{"type":"system","subtype":"init","plugin_errors":[{"plugin":"lint@team","type":"hook-load-failed",
            "message":"hooks.json is not valid JSON"},{"plugin":"","type":"x"},7,{"message":"no name"}]}"#
                .replace('\n', " ");
        let Event::Init(init) = event(&line) else { panic!("not init") };
        let said = |plugin: &str, why: &str| (plugin.to_owned(), why.to_owned());
        assert_eq!(init.plugin_errors(), [said("lint@team", "hooks.json is not valid JSON"), said("", "no name")]);
    }

    #[test]
    fn deltas() {
        let text = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,
            "delta":{"type":"text_delta","text":"po"}},"parent_tool_use_id":null,"session_id":"s","uuid":"u"}"#;
        assert_eq!(event(&text.replace('\n', " ")), Event::TextDelta { text: "po".into(), parent_tool_use_id: None });
        let thinking = r#"{"type":"stream_event","event":{"type":"content_block_delta",
            "delta":{"type":"thinking_delta","thinking":"hm"}},"parent_tool_use_id":"toolu_1"}"#;
        assert_eq!(
            event(&thinking.replace('\n', " ")),
            Event::ThinkingDelta { text: "hm".into(), parent_tool_use_id: Some("toolu_1".into()) }
        );
    }

    #[test]
    fn starts_of_messages_and_thinking() {
        let start =
            r#"{"type":"stream_event","event":{"type":"message_start","message":{}},"parent_tool_use_id":null}"#;
        let nothing = Event::MessageStart {
            id: String::new(),
            model: String::new(),
            usage: Usage::default(),
            parent_tool_use_id: None,
        };
        assert_eq!(event(start), nothing);
        let thinking = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,
            "content_block":{"type":"thinking","thinking":""}},"parent_tool_use_id":"toolu_1"}"#;
        assert_eq!(
            event(&thinking.replace('\n', " ")),
            Event::ThinkingStarted { parent_tool_use_id: Some("toolu_1".into()) }
        );
    }

    #[test]
    fn a_message_says_what_it_counts_as_it_starts_and_as_it_ends() {
        // As Claude Code 2.1.322 passes the API's stream on: the prompt's counts at the start, what was
        // written at the end.
        let start = r#"{"type":"stream_event","event":{"type":"message_start","message":{"model":"claude-opus-5-5",
            "id":"msg_1","role":"assistant","content":[],"usage":{"input_tokens":3,"cache_creation_input_tokens":11,
            "cache_read_input_tokens":7,"cache_creation":{"ephemeral_1h_input_tokens":11},"output_tokens":1}}},
            "parent_tool_use_id":"toolu_0","session_id":"s","uuid":"u"}"#;
        let Event::MessageStart { id, model, usage, parent_tool_use_id } = event(&start.replace('\n', " ")) else {
            panic!("not the start of a message")
        };
        assert_eq!(
            (id.as_str(), model.as_str(), parent_tool_use_id.as_deref()),
            ("msg_1", "claude-opus-5-5", Some("toolu_0"))
        );
        let counted = Usage {
            input_tokens: 3,
            output_tokens: 1,
            cache_read_input_tokens: 7,
            cache_creation_input_tokens: 11,
            cache_ttl: 3600,
        };
        assert_eq!(usage, counted);
        let end = r#"{"type":"stream_event","event":{"type":"message_delta","delta":{"stop_reason":"tool_use",
            "stop_sequence":null},"usage":{"output_tokens":219}},"parent_tool_use_id":null}"#;
        let written = Usage { output_tokens: 219, ..Usage::default() };
        assert_eq!(event(&end.replace('\n', " ")), Event::MessageDelta { usage: written, parent_tool_use_id: None });
        // Hostile: no usage, or one that is no object.
        for end in [
            r#"{"type":"stream_event","event":{"type":"message_delta"}}"#,
            r#"{"type":"stream_event","event":{"type":"message_delta","usage":[1,"x"],"delta":7}}"#,
        ] {
            assert_eq!(event(end), Event::MessageDelta { usage: Usage::default(), parent_tool_use_id: None });
        }
    }

    #[test]
    fn other_stream_events_pass_through() {
        for line in [
            r#"{"type":"stream_event","event":{"type":"content_block_start","content_block":{"type":"text","text":""}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"{"}}}"#,
        ] {
            let Event::Other { kind, subtype, raw } = event(line) else { panic!("not other") };
            assert_eq!(kind, "stream_event");
            assert!(subtype == "content_block_start" || subtype == "content_block_delta");
            assert!(raw.get("event").is_some());
        }
        let Event::Other { kind, subtype, .. } = event(r#"{"type":"stream_event","event":7}"#) else {
            panic!("not other")
        };
        assert_eq!((kind.as_str(), subtype.as_str()), ("stream_event", ""));
    }

    #[test]
    fn assistant() {
        let line = r#"{"type":"assistant","message":{"model":"claude-opus-5-5","id":"msg_1","role":"assistant",
            "content":[{"type":"thinking","thinking":"let me see","signature":"sig"},{"type":"text","text":"pong"},
            {"type":"tool_use","id":"toolu_1","name":"Read","input":{"file_path":"a.txt"}},
            {"type":"server_tool_use","id":"srv_1","name":"web_search","input":{}}, 42],
            "usage":{"input_tokens":3,"output_tokens":5,"cache_read_input_tokens":7,"cache_creation_input_tokens":11,
            "service_tier":"standard"}},"parent_tool_use_id":"toolu_0","session_id":"s","uuid":"u"}"#;
        let Event::Assistant { id, uuid, blocks, model, parent_tool_use_id, usage, error } =
            event(&line.replace('\n', " "))
        else {
            panic!("not assistant")
        };
        assert_eq!((id.as_str(), uuid.as_str(), model.as_str()), ("msg_1", "u", "claude-opus-5-5"));
        assert_eq!(parent_tool_use_id.as_deref(), Some("toolu_0"));
        assert_eq!(error, None);
        let expected = Usage {
            input_tokens: 3,
            output_tokens: 5,
            cache_read_input_tokens: 7,
            cache_creation_input_tokens: 11,
            cache_ttl: 0,
        };
        assert_eq!(usage, expected);
        assert_eq!(blocks.len(), 5);
        assert_eq!(blocks[0], Block::Thinking("let me see".into()));
        assert_eq!(blocks[1], Block::Text("pong".into()));
        let tool_use =
            Block::ToolUse { id: "toolu_1".into(), name: "Read".into(), input: json!({"file_path": "a.txt"}) };
        assert_eq!(blocks[2], tool_use);
        assert!(matches!(&blocks[3], Block::Other(raw) if raw["type"] == "server_tool_use"));
        assert_eq!(blocks[4], Block::Other(json!(42)));
    }

    #[test]
    fn assistant_error_and_missing_message() {
        let line = r#"{"type":"assistant","error":"rate_limit","message":{"content":[{"type":"text"}],"usage":"?"}}"#;
        let Event::Assistant { blocks, model, usage, error, .. } = event(line) else { panic!("not assistant") };
        assert_eq!(blocks, [Block::Text(String::new())]);
        assert_eq!((model.as_str(), usage, error.as_deref()), ("", Usage::default(), Some("rate_limit")));

        let Event::Assistant { blocks, error, .. } = event(r#"{"type":"assistant","message":[1,2],"error":{"a":1}}"#)
        else {
            panic!("not assistant")
        };
        assert!(blocks.is_empty());
        assert_eq!(error, None);
    }

    #[test]
    fn user_tool_results() {
        let line = r#"{"type":"user","message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":"toolu_1","content":"file body"},
            {"type":"tool_result","tool_use_id":"toolu_2","is_error":true,
             "content":[{"type":"text","text":"line 1"},{"type":"image","source":{}},{"type":"text","text":"line 2"},"bare",{}]},
            {"type":"tool_result","tool_use_id":"toolu_3"},
            {"type":"tool_result","content":{"odd":true}}]},"parent_tool_use_id":null}"#;
        let Event::User { blocks, parent_tool_use_id, replay, .. } = event(&line.replace('\n', " ")) else {
            panic!("not user")
        };
        assert_eq!((parent_tool_use_id, replay), (None, false));
        let result = |id: &str, content: &str, is_error| Block::ToolResult {
            tool_use_id: id.into(),
            content: content.into(),
            is_error,
        };
        assert_eq!(
            blocks,
            [
                result("toolu_1", "file body", false),
                result("toolu_2", "line 1\n[image]\nline 2\nbare\n[content]", true),
                result("toolu_3", "", false),
                result("", r#"{"odd":true}"#, false),
            ]
        );
    }

    #[test]
    fn user_text_prompt() {
        let line =
            r#"{"type":"user","message":{"role":"user","content":"do the thing"},"parent_tool_use_id":"toolu_9"}"#;
        assert_eq!(
            event(line),
            Event::User {
                blocks: vec![Block::Text("do the thing".into())],
                parent_tool_use_id: Some("toolu_9".into()),
                uuid: String::new(),
                replay: false,
            }
        );
        let empty = Event::User { blocks: Vec::new(), parent_tool_use_id: None, uuid: String::new(), replay: false };
        assert_eq!(event(r#"{"type":"user"}"#), empty);
        // The caller's own message, replayed when a turn takes it in, under the id it was sent with.
        let replayed = r#"{"type":"user","message":{"role":"user","content":"Also: check the tests."},
            "parent_tool_use_id":null,"isReplay":true,"uuid":"22222222-2222-4222-8222-222222222222"}"#;
        let Event::User { blocks, uuid, replay, .. } = event(&replayed.replace('\n', " ")) else { panic!("not user") };
        assert_eq!(blocks, [Block::Text("Also: check the tests.".into())]);
        assert_eq!((uuid.as_str(), replay), ("22222222-2222-4222-8222-222222222222", true));
        let odd = event(r#"{"type":"user","isReplay":"yes","uuid":7}"#);
        assert!(matches!(odd, Event::User { replay: false, ref uuid, .. } if uuid.is_empty()));
    }

    #[test]
    fn permission_request() {
        let line = r#"{"type":"control_request","request_id":"cli_7","request":{"subtype":"can_use_tool",
            "tool_name":"Bash","input":{"command":"ls"},"tool_use_id":"toolu_1","title":"Claude wants to run ls",
            "display_name":"Run command","description":"ls","decision_reason":"no rule","blocked_path":"C:\\x",
            "permission_suggestions":[{"type":"addRules","behavior":"allow"}]}}"#;
        let expected = PermissionRequest {
            request_id: "cli_7".into(),
            tool_name: "Bash".into(),
            input: json!({"command": "ls"}),
            tool_use_id: Some("toolu_1".into()),
            title: Some("Claude wants to run ls".into()),
            display_name: Some("Run command".into()),
            description: Some("ls".into()),
            decision_reason: Some("no rule".into()),
            suggestions: vec![json!({"type": "addRules", "behavior": "allow"})],
        };
        assert_eq!(event(&line.replace('\n', " ")), Event::Permission(expected));
    }

    #[test]
    fn permission_request_with_only_a_name() {
        let line = r#"{"type":"control_request","request_id":"r","request":{"subtype":"can_use_tool","tool_name":"Read",
            "permission_suggestions":null,"blocked_path":null}}"#;
        let Event::Permission(request) = event(&line.replace('\n', " ")) else { panic!("not a permission request") };
        assert_eq!(request.input, Value::Null);
        assert_eq!((request.tool_use_id, request.suggestions), (None, Vec::new()));
    }

    #[test]
    fn other_control_requests_are_unsupported() {
        let hook =
            r#"{"type":"control_request","request_id":"r1","request":{"subtype":"hook_callback","callback_id":"h"}}"#;
        assert_eq!(parse_line(hook), Parsed::Unsupported { request_id: "r1".into(), subtype: "hook_callback".into() });
        // One for a server of the caller's is passed to it, whatever it holds.
        let mcp = r#"{"type":"control_request","request_id":"r2","request":{"subtype":"mcp_message"}}"#;
        let nothing = Parsed::Host { request_id: "r2".into(), server: String::new(), message: Value::Null };
        assert_eq!(parse_line(mcp), nothing);
        let empty = Parsed::Unsupported { request_id: String::new(), subtype: String::new() };
        assert_eq!(parse_line(r#"{"type":"control_request"}"#), empty);
    }

    #[test]
    fn usage_says_how_long_the_cache_keeps_what_was_written() {
        // As Claude Code 2.1.322 reports a reply's usage on a subscription: written for an hour.
        let hour = json!({"input_tokens": 2, "cache_read_input_tokens": 37091, "cache_creation_input_tokens": 2487,
            "cache_creation": {"ephemeral_1h_input_tokens": 2487, "ephemeral_5m_input_tokens": 0}, "output_tokens": 9});
        assert_eq!((usage(&hour).cache_ttl, usage(&hour).cache_read_input_tokens), (3600, 37091));
        let minutes = json!({"cache_creation": {"ephemeral_1h_input_tokens": 0, "ephemeral_5m_input_tokens": 12}});
        assert_eq!(usage(&minutes).cache_ttl, 300);
        // Nothing written, nothing said, or nonsense: not known.
        for vague in
            [json!({"cache_creation": {"ephemeral_1h_input_tokens": 0}}), json!({}), json!({"cache_creation": 7})]
        {
            assert_eq!(usage(&vague).cache_ttl, 0);
        }
    }

    #[test]
    fn control_responses() {
        let ok = r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_1","response":{}}}"#;
        assert_eq!(parse_line(ok), Parsed::Nothing);
        let failed =
            r#"{"type":"control_response","response":{"subtype":"error","request_id":"req_2","error":"nope"}}"#;
        assert_eq!(event(failed), Event::Error("control request req_2 failed: nope".into()));
        let vague = r#"{"type":"control_response","response":{"subtype":"error"}}"#;
        assert_eq!(event(vague), Event::Error("control request  failed: unknown error".into()));
        assert_eq!(parse_line(r#"{"type":"control_response"}"#), Parsed::Nothing);
        // Which request an answer is to, and why it was refused.
        assert_eq!(answer(ok), Some(("req_1".into(), None)));
        assert_eq!(answer(failed), Some(("req_2".into(), Some("nope".into()))));
        assert_eq!(answer(vague), Some((String::new(), Some("unknown error".into()))));
        let said = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"control_response"}]}}"#;
        assert_eq!((answer(said), answer("control_response"), answer("{\"type\":")), (None, None, None));
        let ready = r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_1","response":{
            "models":[{"value":"default","resolvedModel":"claude-opus-5-5","displayName":"Default (recommended)",
            "description":"Opus 5.5 · Best","supportedEffortLevels":["low","high"],"supportsAutoMode":true},{"value":""},7],
            "account":{"email":"a@b.c","organization":"Org","subscriptionType":"Claude Max"},"claude_code_version":"2.1.0"}}}"#;
        let Event::Ready(info) = event(&ready.replace('\n', " ")) else { panic!("not ready") };
        assert_eq!(info.models.len(), 1, "nameless and mistyped entries are dropped");
        assert_eq!((info.models[0].resolved.as_str(), info.models[0].efforts.len()), ("claude-opus-5-5", 2));
        assert_eq!(
            (info.account.email.as_str(), info.account.subscription.as_str(), info.version.as_str()),
            ("a@b.c", "Claude Max", "2.1.0")
        );
    }

    #[test]
    fn mcp_status_answers() {
        // As Claude Code 2.1.322 answers: a connector of the account, one to sign in to, one that failed.
        let line = r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_2","response":{
            "mcpServers":[{"name":"claude.ai Fish.Audio","status":"connected","transport":"claudeai-proxy",
            "scope":"claudeai","source":"claudeai","tools":[{"name":"a"},{"name":"b"}]},
            {"name":"claude.ai Gmail","status":"needs-auth","scope":"claudeai","tools":[]},
            {"name":"files","status":"failed","scope":"user","error":"spawn ENOENT"},{"status":"connected"},7]}}}"#;
        let Event::McpStatus(servers) = event(&line.replace('\n', " ")) else { panic!("not an MCP status") };
        let seen: Vec<(&str, &str, &str, usize)> =
            servers.iter().map(|s| (s.name.as_str(), s.status.as_str(), s.source.as_str(), s.tools)).collect();
        assert_eq!(
            seen,
            [
                ("claude.ai Fish.Audio", "connected", "claudeai", 2),
                ("claude.ai Gmail", "needs-auth", "claudeai", 0),
                ("files", "failed", "user", 0)
            ]
        );
        assert_eq!(servers[2].error, "spawn ENOENT");
        let none = r#"{"type":"control_response","response":{"subtype":"success","response":{"mcpServers":[]}}}"#;
        assert_eq!(event(none), Event::McpStatus(Vec::new()));
    }

    #[test]
    fn context_usage_answers() {
        // As Claude Code 2.1.322 answers `get_context_usage` (shortened: it also sends the grid it draws and
        // what each memory file, skill and MCP tool takes).
        let line = r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_3","response":{
            "categories":[{"id":"system_prompt","name":"System prompt","tokens":3213,"color":"promptBorder",
            "kind":"used"},{"id":"mcp_tools_deferred","name":"MCP tools (deferred)","tokens":32959,
            "isDeferred":true,"kind":"deferred"},{"tokens":5},"junk",{"id":"messages","name":"Messages",
            "tokens":-4,"kind":"used"}],"totalTokens":24058,"maxTokens":1000000,"gridRows":[[]]}}}"#;
        let Event::ContextUsage(usage) = event(&line.replace('\n', " ")) else { panic!("not a context usage") };
        let seen: Vec<_> = usage.categories.iter().map(|c| (c.id.as_str(), c.tokens, c.kind.as_str())).collect();
        assert_eq!(
            seen,
            [("system_prompt", 3213, "used"), ("mcp_tools_deferred", 32_959, "deferred"), ("messages", 0, "used")]
        );
        assert_eq!(usage.categories[0].name, "System prompt");
        assert_eq!(usage.details, [], "none said");

        // What the categories are made of, as the same version says it (shortened likewise).
        let line = r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_4","response":{
            "categories":[{"id":"skills","name":"Skills","tokens":7822,"kind":"used"}],"totalTokens":26003,
            "maxTokens":1000000,"memoryFiles":[{"path":"/work/CLAUDE.md","type":"Project","tokens":812},{"tokens":4}],
            "mcpTools":[{"name":"create_issue","serverName":"github","tokens":310,"isLoaded":true},
            {"name":"list_issues","serverName":"github","tokens":290},
            {"name":"search","serverName":"docs","tokens":120,"isLoaded":false}],
            "skills":{"totalSkills":2,"includedSkills":2,"tokens":7822,"skillFrontmatter":[
            {"name":"fstack:four-mode","source":"syncedSkills","path":"/p/four-mode/SKILL.md","tokens":105},
            {"name":"pdf","source":"userSettings","tokens":0},{"source":"built-in","tokens":9},"junk"]},
            "messageBreakdown":{"toolCallTokens":1200,"toolResultTokens":40100,"attachmentTokens":0,
            "assistantMessageTokens":5100,"userMessageTokens":-3,"unattributedTokens":1644,"toolCallsByType":[]}}}}"#;
        let Event::ContextUsage(usage) = event(&line.replace('\n', " ")) else { panic!("not a context usage") };
        let seen: Vec<_> = usage.details.iter().map(|d| (d.category.as_str(), d.name.as_str(), d.tokens)).collect();
        let said = [
            ("skills", "fstack:four-mode", 105),
            ("skills", "pdf", 1),
            ("memory_files", "/work/CLAUDE.md", 812),
            ("mcp_tools", "github", 310),
            ("mcp_tools", "github", 290),
            ("messages", "tool_calls", 1200),
            ("messages", "tool_results", 40_100),
            ("messages", "assistant", 5100),
        ];
        assert_eq!(seen, said, "nameless, empty and unloaded ones are left out");
        let hostile = r#"{"type":"control_response","response":{"subtype":"success","response":{"categories":[],
            "skills":"many","memoryFiles":{"path":"x"},"mcpTools":[7,null],"messageBreakdown":[1,2]}}}"#;
        let Event::ContextUsage(usage) = event(&hostile.replace('\n', " ")) else { panic!("not a context usage") };
        assert_eq!(usage.details, []);
    }

    #[test]
    fn plan_usage_answers() {
        // As Claude Code 2.1.322 answers `get_usage` with `skip_behaviors` (shortened: it also sends the
        // session's totals, the server's own rows of limits, spend, and more fields under code names).
        let line = r#"{"type":"control_response","response":{"subtype":"success","request_id":"req_2","response":{
            "session":{"total_cost_usd":0,"model_usage":{}},"subscription_type":"team","rate_limits_available":true,
            "rate_limits":{"five_hour":{"utilization":1,"resets_at":"2026-11-12T19:09:59.569441+00:00",
            "limit_dollars":null},"seven_day":{"utilization":11,"resets_at":"2026-11-19T02:59:59.569461+00:00"},
            "seven_day_oauth_apps":null,"seven_day_opus":null,"seven_day_sonnet":{"utilization":null},
            "tangelo":null,"extra_usage":{"is_enabled":false,"utilization":null},
            "limits":[{"kind":"weekly_scoped","percent":21,"scope":{"model":{"display_name":"Fable"}}}],
            "model_scoped":[{"display_name":"Fable","utilization":21,"resets_at":"2026-11-19T02:59:59.569637+00:00"},
            {"display_name":" ","utilization":5},{"display_name":"Odd","utilization":"lots"},7]},"behaviors":null}}}"#;
        let Event::PlanUsage(usage) = event(&line.replace('\n', " ")) else { panic!("not a plan usage") };
        assert_eq!((usage.subscription.as_str(), usage.available), ("team", true));
        let limits = usage.limits.expect("limits");
        let seen = |windows: &[RateWindow]| -> Vec<(String, f64, u64)> {
            windows.iter().map(|w| (w.name.clone(), w.utilization, w.resets_at)).collect()
        };
        let plan = [("five_hour".to_owned(), 0.01, 1_794_510_599), ("seven_day".to_owned(), 0.11, 1_795_057_199)];
        assert_eq!(seen(&limits.windows), plan, "null and numberless windows are left out");
        let fable = [("Fable".to_owned(), 0.21, 1_795_057_199)];
        assert_eq!(seen(limits.models.as_deref().expect("models")), fable, "nameless and mistyped ones too");

        // An API key: no plan limits. Anthropic's usage page did not answer: none known.
        let none = r#"{"type":"control_response","response":{"subtype":"success","response":{
            "subscription_type":null,"rate_limits_available":false,"rate_limits":null,"behaviors":null}}}"#;
        let Event::PlanUsage(usage) = event(&none.replace('\n', " ")) else { panic!("not a plan usage") };
        assert_eq!((usage.subscription.as_str(), usage.available, usage.limits), ("", false, None));
        let failed = r#"{"type":"control_response","response":{"response":{"rate_limits_available":true,
            "rate_limits":null}}}"#;
        let Event::PlanUsage(usage) = event(&failed.replace('\n', " ")) else { panic!("not a plan usage") };
        assert_eq!((usage.available, usage.limits), (true, None));
        // Answered from what Claude Code kept: nothing is known of the models' windows. Out of range is clamped.
        let kept = r#"{"type":"control_response","response":{"response":{"rate_limits":{
            "five_hour":{"utilization":250,"resets_at":7},"seven_day":{"utilization":-3}}}}}"#;
        let Event::PlanUsage(usage) = event(&kept.replace('\n', " ")) else { panic!("not a plan usage") };
        assert!(usage.available, "limits that came say they apply");
        let limits = usage.limits.expect("limits");
        assert_eq!(seen(&limits.windows), [("five_hour".to_owned(), 1.0, 0), ("seven_day".to_owned(), 0.0, 0)]);
        assert_eq!(limits.models, None);
        let no_models = r#"{"type":"control_response","response":{"response":{"rate_limits":{"model_scoped":[]}}}}"#;
        let Event::PlanUsage(usage) = event(no_models) else { panic!("not a plan usage") };
        assert_eq!(usage.limits.and_then(|limits| limits.models), Some(Vec::new()));
        let odd = r#"{"type":"control_response","response":{"response":{"rate_limits":[1,2]}}}"#;
        assert!(matches!(event(odd), Event::PlanUsage(PlanUsage { limits: None, .. })));
    }

    #[test]
    fn answers_this_crate_does_not_know_pass_through() {
        let unknown = r#"{"type":"control_response","response":{"subtype":"success","response":{"rows":[1]}}}"#;
        let Event::Other { kind, subtype, raw } = event(unknown) else { panic!("not other") };
        assert_eq!(
            (kind.as_str(), subtype.as_str(), &raw["response"]["response"]["rows"][0]),
            ("control_response", "success", &json!(1))
        );
        let done = r#"{"type":"control_response","response":{"subtype":"success","response":{}}}"#;
        assert_eq!(parse_line(done), Parsed::Nothing, "an acknowledgement says nothing");
        let failed = r#"{"type":"control_response","response":{"subtype":"error","request_id":"req_2","error":"x"}}"#;
        assert!(matches!(event(failed), Event::Error(why) if is_refusal(&why)));
        assert!(!is_refusal("unparseable line"));
    }

    #[test]
    fn iso_times() {
        assert_eq!(unix_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_time("2026-11-12T19:09:59.569441+00:00"), Some(1_794_510_599));
        assert_eq!(unix_time(" 2026-11-12t20:09:59+01:00 "), Some(1_794_510_599));
        assert_eq!(unix_time("2026-11-12 14:09:59-0500"), Some(1_794_510_599));
        assert_eq!(unix_time("2026-11-12T21:09:59.5+02"), Some(1_794_510_599));
        assert_eq!(unix_time("2024-02-29T00:00:00Z"), Some(1_709_164_800));
        assert_eq!(unix_time("2000-03-01T12:30:00.000Z"), Some(951_913_800));
        for wrong in [
            "",
            "2026-11-12",
            "2026-11-12T19:09:59",
            "2026-13-01T00:00:00Z",
            "2025-02-29T00:00:00Z",
            "2026-11-12T24:00:00Z",
            "1969-12-31T23:59:59Z",
            "2026-11-12T19:09:59.Z",
            "2026-11-12T19:09:59+1:00",
            "2026-11-12T19:09:59+25:00",
            "2026-11-12T19:09:59Zjunk",
            "+2026-11-12T19:09:59Z",
            "２０２６-11-12T19:09:59Z",
            "2026-11-12T19:09:5\u{e9}Z",
            "2026-11-12T19:09:59+0\u{e9}:00",
            "2026-11-12T19:09:59+0\u{e9}0",
        ] {
            assert_eq!(unix_time(wrong), None, "{wrong:?}");
        }
    }

    #[test]
    fn cancel_request() {
        let line = r#"{"type":"control_cancel_request","request_id":"cli_7"}"#;
        assert_eq!(event(line), Event::PermissionCancelled { request_id: "cli_7".into() });
    }

    #[test]
    fn result() {
        let line = r#"{"type":"result","subtype":"success","is_error":false,"duration_ms":1234,"duration_api_ms":1000,
            "num_turns":1,"result":"pong","session_id":"s1","total_cost_usd":0.0125,
            "usage":{"input_tokens":10,"output_tokens":4},"permission_denials":[{"tool_name":"Bash"},{}],
            "queued_turn_count":1}"#;
        let Event::Result(result) = event(&line.replace('\n', " ")) else { panic!("not a result") };
        assert_eq!(
            (result.subtype.as_str(), result.is_error, result.result.as_deref()),
            ("success", false, Some("pong"))
        );
        assert_eq!(result.session_id, "s1");
        assert_eq!(result.total_cost_usd, Some(0.0125));
        assert_eq!(result.usage, Usage { input_tokens: 10, output_tokens: 4, ..Usage::default() });
        assert_eq!(result.queued_turn_count, 1);
        assert!(result.model_usage.is_empty(), "no models counted");
    }

    #[test]
    fn a_result_counts_what_every_model_used() {
        // As Claude Code 2.1 writes it: running totals by model, the subagents' requests among them.
        let line = r#"{"type":"result","subtype":"success","total_cost_usd":0.0112,"usage":{"output_tokens":219},
            "modelUsage":{"claude-opus-5-5":{"inputTokens":8,"outputTokens":227,"cacheReadInputTokens":43367,
            "cacheCreationInputTokens":61445,"webSearchRequests":0,"costUSD":0.0112,"contextWindow":1000000},
            "claude-haiku-5-5":{"inputTokens":"many","outputTokens":-4,"costUSD":"free"},"odd":7,"none":{}}}"#;
        let Event::Result(result) = event(&line.replace('\n', " ")) else { panic!("not a result") };
        let names: Vec<&str> = result.model_usage.iter().map(|used| used.model.as_str()).collect();
        assert_eq!(names, ["claude-haiku-5-5", "claude-opus-5-5", "none"], "by name; what is no object is skipped");
        assert_eq!(result.model_usage[0], ModelUsage { model: "claude-haiku-5-5".into(), ..ModelUsage::default() });
        let opus = &result.model_usage[1];
        assert_eq!((opus.input_tokens, opus.output_tokens), (8, 227));
        assert_eq!((opus.cache_read_input_tokens, opus.cache_creation_input_tokens), (43_367, 61_445));
        assert!((opus.cost_usd - 0.0112).abs() < 1e-12);
        assert_eq!(result.context_window, 1_000_000);
    }

    #[test]
    fn result_with_wrong_types() {
        let line = r#"{"type":"result","subtype":"error_max_turns","is_error":true,
            "total_cost_usd":"free","usage":[]}"#;
        let Event::Result(result) = event(&line.replace('\n', " ")) else { panic!("not a result") };
        assert!(result.is_error);
        assert_eq!((result.result, result.total_cost_usd, result.usage), (None, None, Usage::default()));
    }

    #[test]
    fn retry() {
        let line = r#"{"type":"system","subtype":"api_retry","attempt":2,"max_retries":10,"retry_delay_ms":4000,
            "error_status":529,"error":"overloaded"}"#;
        let expected =
            Event::Retry { attempt: 2, max_retries: 10, delay_ms: 4000, error: "overloaded (HTTP 529)".into() };
        assert_eq!(event(&line.replace('\n', " ")), expected);
        let bare = r#"{"type":"system","subtype":"api_retry","error_status":null,"error":"unknown"}"#;
        assert_eq!(event(bare), Event::Retry { attempt: 0, max_retries: 0, delay_ms: 0, error: "unknown".into() });
        let status_only = r#"{"type":"system","subtype":"api_retry","error_status":500}"#;
        assert!(matches!(event(status_only), Event::Retry { error, .. } if error == "HTTP 500"));
    }

    #[test]
    fn other_system_and_unknown_types() {
        let Event::Other { kind, subtype, raw } = event(r#"{"type":"system","subtype":"hook_started","x":1}"#) else {
            panic!("not other")
        };
        assert_eq!((kind.as_str(), subtype.as_str()), ("system", "hook_started"));
        assert_eq!(raw["x"], 1);

        let Event::Other { kind, subtype, .. } = event(r#"{"type":"auth_status","isAuthenticating":false}"#) else {
            panic!("not other")
        };
        assert_eq!((kind.as_str(), subtype.as_str()), ("auth_status", ""));

        assert!(matches!(event("{}"), Event::Other { kind, .. } if kind.is_empty()));
        assert!(matches!(event(r#"{"type":["system"],"subtype":5}"#), Event::Other { kind, subtype, .. }
            if kind.is_empty() && subtype.is_empty()));
    }

    #[test]
    fn session_state_frames() {
        // As Claude Code 2.1.322 sends them to a host that asked.
        let running = r#"{"type":"system","subtype":"session_state_changed","state":"running","sdk_host_only":true}"#;
        assert_eq!(event(running), Event::SessionState("running".into()));
        let idle = r#"{"type":"system","subtype":"session_state_changed","state":"idle"}"#;
        assert_eq!(event(idle), Event::SessionState("idle".into()));
    }

    #[test]
    fn lines_that_are_not_messages() {
        for line in ["", "   \r\n", "[SandboxDebug] starting", "null", "42", "\"text\"", "[1,2]", "\u{feff}{}"] {
            assert_eq!(parse_line(line), Parsed::Nothing, "{line:?}");
        }
    }

    #[test]
    fn hostile_lines_become_errors() {
        let truncated = r#"{"type":"assistant","message":{"content":[{"type":"te"#;
        let deep = format!("{{\"type\":{}", "[".repeat(100_000));
        let long_garbage = format!("{{{}", "\u{1f980}".repeat(10_000));
        for line in
            [truncated, "{\"type\":\"user\"} trailing", "{'type':'user'}", "{\0}", deep.as_str(), long_garbage.as_str()]
        {
            let Event::Error(message) = event(line) else { panic!("not an error: {line:.40}") };
            assert!(message.starts_with("unparseable line"));
            assert!(message.chars().count() < 400, "the echoed line is cut short");
        }
    }

    #[test]
    fn surrounding_whitespace_is_ignored() {
        assert!(matches!(event("  {\"type\":\"user\"}\r\n"), Event::User { .. }));
    }
}
