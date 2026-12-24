//! Screens drawn offscreen and saved as PNGs, to look at the design in
//! every scheme without opening the app. Run by hand:
//! `ATROXABOT_SNAPSHOTS=<folder> cargo test -p atroxabot snapshots -- --ignored`
//! `ATROXABOT_SNAPSHOT_SCALE=2` draws them at twice the pixels, as a high-density screen shows the app.
//! `ATROXABOT_SNAPSHOT_COLOR=#97c87c` gives the first agent that colour, for pictures of it in another one's.
//! `ATROXABOT_SNAPSHOT_THEMES=black,ocean` draws those themes only, and `ATROXABOT_SNAPSHOT_SCENES=welcome,chat`
//! those scenes.

use std::path::{Path, PathBuf};

use atroxabot_core::git::{Change, Commit, GitFile, GitStatus, PullRequest, PullState, Report, Web};
use atroxabot_core::skills::{self, Catalog, Elsewhere, Group, Origin, Skill, Source};
use atroxabot_core::speech::{OwnWord, Pace, Said};
use atroxabot_core::stats::{Ledger, Record, day_of};
use atroxabot_core::update::{Release, Staged, Version};
use atroxabot_core::worktree;
use atroxabot_core::{
    AcpCatalog, AcpEffort, AcpError, AcpInfo, AcpModel, Agent, AgentEvent, Amount, Ask, Autonomy, Balance, Block,
    ClaudeError, ClaudeInfo, ClaudeMcpServer, ClaudeModel, CodexAccount, CodexError, CodexInfo, CodexModel, Config,
    Connection, ConnectionKind, ContextPart, Entry, LimitWindow, Limits, McpServer, Model, PlanCheck, PlanError, Reply,
    Session, Spent, ToolUse, Usage, VoiceSettings, Worktree, unix_now,
};
use atroxabot_voice::CallState;

use super::agent_form::AgentForm;
use super::call::CallView;
use super::menu::Menu;
use super::panel::DiffView;
use super::question::QuestionForm;
use super::settings::{Adding, Settings, Tab};
use super::skills::Fetched;
use super::speech::Engine;
use super::spotlight::Spotlight;
use super::stats::StatsView;
use super::thread::Thread;
use super::update::Updater;
use super::{Cli, Modal, Shell};
use crate::gpu::Offscreen;
use crate::image::ImageAtlas;
use crate::paint::{Painter, Rect};
use crate::pill::{Mode, Pill};
use crate::text::{Fonts, GlyphAtlas};
use crate::theme::Scheme;
use crate::ui::Ui;

/// Logical size of every snapshot, drawn at a scale of one unless `ATROXABOT_SNAPSHOT_SCALE` says more.
const SIZE: (u32, u32) = (1440, 900);

/// Where the side panel's first subagent row and its first command in the background are, for the scenes
/// whose mouse rests on them.
const STOP_ROWS: (f32, f32) = (266.0, 368.0);

/// How far off the plan's short window and its week start over in the scenes that show them, in seconds:
/// "in 3h 12m" and "in 2d 4h". Each is most of a minute past what it reads as, so that it reads the same
/// when the scene is drawn some seconds after it was built.
const STARTS_OVER: (u64, u64) = (3 * 3600 + 12 * 60 + 55, 2 * 86_400 + 4 * 3600 + 55);

/// Where the plan of a scene's account stands, reported a few minutes ago.
fn plan_limits() -> Limits {
    let window = |name: &str, used, starts_over| LimitWindow {
        name: name.into(),
        used,
        resets: unix_now() + starts_over,
        label: String::new(),
    };
    Limits {
        at: unix_now() - 420,
        status: "allowed".into(),
        resets: 0,
        kind: String::new(),
        windows: vec![window("five_hour", 0.34, STARTS_OVER.0), window("seven_day", 0.82, STARTS_OVER.1)],
    }
}

/// A Monday at noon (UTC), 4 March 2024: no provider charges a peak price then.
const QUIET: u64 = 1_709_553_600;

/// That Monday a little past two at night (UTC), in the hours DeepSeek charges its peak price,
/// which end at four.
const PEAK: u64 = 1_709_517_620;

/// Whether `name` is among those the environment variable `list` asks for, which asks for all when it is not set.
pub(super) fn asked_for(list: &str, name: &str) -> bool {
    std::env::var(list).map_or(true, |asked| asked.split(',').any(|asked| asked.trim() == name))
}

/// The scale the snapshots are drawn at: 1, or what `ATROXABOT_SNAPSHOT_SCALE` asks for (1 to 4).
pub(super) fn scale() -> f32 {
    let asked = std::env::var("ATROXABOT_SNAPSHOT_SCALE").ok().and_then(|scale| scale.parse::<f32>().ok());
    asked.filter(|scale| (1.0..=4.0).contains(scale)).unwrap_or(1.0)
}

/// The size of a snapshot in pixels.
pub(super) fn pixel_size() -> (u32, u32) {
    ((SIZE.0 as f32 * scale()).round() as u32, (SIZE.1 as f32 * scale()).round() as u32)
}

#[test]
#[ignore = "draws on the GPU; run by hand to look at the design"]
fn snapshots() {
    // Every scene is an app of its own, all of them at once: more than the stack of a test's thread holds.
    let drawn = std::thread::Builder::new().stack_size(64 << 20).spawn(draw_scenes).expect("a thread").join();
    if let Err(why) = drawn {
        std::panic::resume_unwind(why);
    }
}

/// Draws every scene of the app.
fn draw_scenes() {
    let Some(dir) = std::env::var_os("ATROXABOT_SNAPSHOTS").map(PathBuf::from) else { return };
    let Some(mut gpu) = Offscreen::new() else { return };
    std::fs::create_dir_all(&dir).expect("snapshot folder");
    let fonts = Fonts::load();
    for scheme in Scheme::ALL.into_iter().filter(|scheme| asked_for("ATROXABOT_SNAPSHOT_THEMES", scheme.key())) {
        let mut welcome = shell();
        welcome.current = None;
        welcome.files_picked(vec!["C:\\shots\\error.png".into(), "C:\\code\\parser\\notes.md".into()]);
        // An approval waits; with something written in the message box, a no takes it as its reason.
        let approval = |written: &str| {
            let mut asking = shell();
            if let Some(thread) = asking.thread_mut() {
                thread.busy = true;
                thread.asks.push(Ask {
                    id: "a".into(),
                    tool: "Bash".into(),
                    input: "{}".into(),
                    summary: "cargo test --workspace".into(),
                    reason: "This command is not on the allowed list.".into(),
                    call: String::new(),
                    always: true,
                    ..Ask::default()
                });
            }
            asking.composer.editor.insert(written);
            asking
        };
        // Codex asks, with a kind of command that can always be allowed.
        let mut codex_asks = approval("");
        if let Some(ask) = codex_asks.thread_mut().and_then(|thread| thread.asks.first_mut()) {
            ask.summary = "git commit -m \"Parse unknown escapes\"".into();
            ask.reason = "The sandboxed command failed. Allow git commit outside the sandbox?".into();
            ask.scope = "git commit".into();
        }
        let mut model = shell();
        model.open_menu(Menu::Model, Rect::new(474.0, 836.0, 150.0, 30.0));
        // An account with every model: the current ones, then the earlier versions under a line.
        let every_models = || {
            let mut models = shell();
            let mut every = claude("me@example.com", "Claude Max");
            let named = |id: &str, description: &str| ClaudeModel {
                value: id.into(),
                resolved: id.into(),
                description: description.into(),
                efforts: ["low", "medium", "high", "xhigh", "max"].map(str::to_owned).into(),
                ..ClaudeModel::default()
            };
            every.models.extend([
                named("claude-fable-5-1", "Fable 5.1 · Most capable"),
                named("claude-haiku-4-5-20251001", "Haiku 4.5 · Fastest for quick answers"),
                named("claude-sonnet-5", "Sonnet 5 · Efficient for routine tasks"),
                named("claude-opus-5", "Opus 5 · Best for everyday, complex tasks"),
                named("claude-opus-4-8", "Opus 4.8 · Best for everyday, complex tasks"),
                named("claude-sonnet-4-6", "Sonnet 4.6 · Efficient for routine tasks"),
                named("claude-mythos-5-2", ""),
                named("claude-mythos-5-1", ""),
            ]);
            models.claude_info(Connection::CLAUDE_AGENT, Ok(every));
            models.open_menu(Menu::Model, Rect::new(474.0, 836.0, 150.0, 30.0));
            models
        };
        let mut folder = shell();
        folder.open_menu(Menu::Folder, Rect::new(1254.0, 47.0, 98.0, 30.0));
        let mut provider = shell();
        provider.open_menu(Menu::Provider, Rect::new(1152.0, 47.0, 96.0, 30.0));
        let mut spotlight = shell();
        spotlight.modal = Some(Modal::Spotlight(Box::default()));
        let mut searching = shell();
        let mut typed = Spotlight::default();
        typed.insert("re", &mut Vec::new());
        searching.modal = Some(Modal::Spotlight(Box::new(typed)));
        let mut stats = shell();
        let seen = |used: [f64; 2]| Limits {
            at: unix_now() - 5_400,
            status: "allowed".into(),
            resets: 0,
            kind: String::new(),
            windows: vec![
                LimitWindow {
                    name: "five_hour".into(),
                    used: used[0],
                    resets: unix_now() + 7_300,
                    label: String::new(),
                },
                LimitWindow {
                    name: "seven_day".into(),
                    used: used[1],
                    resets: unix_now() + 250_000,
                    label: String::new(),
                },
            ],
        };
        stats.set_limits(
            [("claude-agent".to_owned(), seen([0.31, 0.61])), ("work".to_owned(), seen([0.08, 0.93]))].into(),
        );
        let mut view = StatsView::default();
        view.loaded(ledger([&stats.agents[0].id, &stats.agents[1].id]));
        let mut further = shell();
        let mut down = StatsView::default();
        down.loaded(ledger([&further.agents[0].id, &further.agents[1].id]));
        down.scroll_down(900.0);
        further.modal = Some(Modal::Stats(Box::new(down)));
        stats.modal = Some(Modal::Stats(Box::new(view)));
        let mut loading = shell();
        loading.modal = Some(Modal::Stats(Box::default()));
        let panel = || {
            let mut shell = shell();
            shell.config.panel = true;
            shell.git.folder = shell.work_folder();
            shell.git.status = Some(repository());
            shell
        };
        let mut branch = panel();
        branch.open_menu(Menu::Branch, Rect::new(1120.0, 318.0, 288.0, 36.0));
        let mut plain = panel();
        plain.git.status = None;
        // The branch is on a pull request: its icon says how it stands, a line under it which one.
        let on_pull = |state| {
            let mut shell = panel();
            let branch = repository().branch;
            shell.git.pull_branch.clone_from(&branch);
            shell.git.pull = Some(PullRequest {
                branch,
                number: 128,
                state,
                title: "Escaped quotes end a string no more".into(),
                url: "https://github.com/me/parser/pull/128".into(),
            });
            shell
        };
        // A session on DeepSeek's own API: what its account has left, under what the session used.
        let on_deepseek = |balance: Result<Balance, String>, at: u64| {
            let mut shell = panel();
            shell.config.connections.push(Connection {
                id: "ds".into(),
                kind: ConnectionKind::OpenAi,
                name: "DeepSeek".into(),
                base_url: "https://api.deepseek.com".into(),
                api_key: Some("sk-secret".into()),
                ..Connection::default()
            });
            // As `Client::models` reads its list: V4 Pro takes no pictures, and both can be told not to think.
            let listed = |id: &str, kinds: &[&str], (input, output, cached): (f64, f64, f64)| Model {
                id: id.into(),
                input_cost_per_million: input,
                output_cost_per_million: output,
                cache_read_cost_per_million: Some(cached),
                input_types: kinds.iter().map(|&kind| kind.to_owned()).collect(),
                context_window: 1_048_576,
                reasoning_levels: ["none", "low", "high", "max"].map(str::to_owned).into(),
                default_effort: "high".into(),
                max_output_tokens: 393_216,
                ..Model::default()
            };
            let models = vec![
                listed("deepseek-flash", &["text", "image"], (0.15, 0.60, 0.003)),
                listed("deepseek-v4-pro", &["text"], (0.66, 1.98, 0.022)),
            ];
            shell.models_loaded("ds", Ok(models));
            let agent = Agent {
                connection: "ds".into(),
                model: "deepseek-v4-pro".into(),
                effort: String::new(),
                ..shell.agents[0].clone()
            };
            shell.update_agent(agent, &mut Vec::new());
            if let Some(thread) = shell.thread_mut() {
                thread.session.provider.clear();
            }
            // Asked and answered, as the panel does when it first shows it.
            shell.check_balance("ds", 0, &mut Vec::new());
            shell.balance_checked("ds", balance);
            shell.clock = Some(at);
            shell
        };
        let held = |currency: &str, [total, granted, topped_up]: [&str; 3]| Amount {
            currency: currency.into(),
            total: total.into(),
            granted: granted.into(),
            topped_up: topped_up.into(),
        };
        let dollars = || Balance { available: true, amounts: vec![held("USD", ["12.34", "2.34", "10.00"])] };
        let two = Balance {
            available: true,
            amounts: vec![held("USD", ["12.34", "2.34", "10.00"]), held("CNY", ["110.00", "", ""])],
        };
        let gone = Balance { available: false, amounts: vec![held("USD", ["0.00", "0.00", "0.00"])] };
        let mut deepseek_models = on_deepseek(Ok(dollars()), QUIET);
        deepseek_models.open_menu(Menu::Model, Rect::new(474.0, 836.0, 150.0, 30.0));
        // Its account's limits were last reported a while ago: the panel says since when.
        plain.set_limits([("claude-agent".to_owned(), seen([0.31, 0.61]))].into());
        // A turn with subagents: their cards in the conversation and their list in the side
        // panel, and one of them open.
        let delegate = |open: Option<&str>| {
            let mut delegating = panel();
            let turn = delegating.current.clone().unwrap_or_default();
            delegating.send(
                "Find where escapes are handled and what tests cover them",
                false,
                vec!["C:\\shots\\failing-test.png".into(), "C:\\code\\parser\\notes.md".into()],
                &mut Vec::new(),
            );
            let call = |id: &str, name: &str, input: serde_json::Value| {
                AgentEvent::ToolCall(ToolUse {
                    id: id.into(),
                    name: name.into(),
                    input: input.to_string(),
                    ..ToolUse::default()
                })
            };
            let sub =
                |parent: &str, event: AgentEvent| AgentEvent::Sub { parent: parent.into(), event: Box::new(event) };
            let brief = |kind: &str, about: &str| serde_json::json!({ "subagent_type": kind, "description": about, "prompt": format!("{about}. Report the files and line numbers you find, nothing else.") });
            for event in [
                AgentEvent::Text("I'll look at both sides at once.".into()),
                call("a1", "Agent", brief("Explore", "Find the escape handling")),
                call("a2", "Agent", brief("general-purpose", "List the tokenizer tests")),
                sub("a1", AgentEvent::Text("Searching the tokenizer for escape branches.".into())),
                sub("a1", call("g1", "Grep", serde_json::json!({ "pattern": "'\\\\\\\\'", "path": "src" }))),
                AgentEvent::ToolResult { id: "g1".into(), output: "src/tokenizer.rs:41".into(), is_error: false },
                sub("a1", call("r1", "Read", serde_json::json!({ "file_path": "src/tokenizer.rs" }))),
                sub(
                    "a1",
                    AgentEvent::Text(
                        "The escape branch is at `src/tokenizer.rs:41`; it advances by one character only.".into(),
                    ),
                ),
                AgentEvent::Activity { id: "a1".into(), text: "Reading src/tokenizer.rs · 2 tool calls".into() },
                AgentEvent::Activity { id: "a2".into(), text: "Done · 3 tool calls · 28.8k tokens · 12s".into() },
                AgentEvent::Background { id: "b1".into(), what: "Watch the release build".into(), ended: false },
                AgentEvent::ToolResult {
                    id: "a2".into(),
                    output: "14 tests in tests/tokenizer.rs".into(),
                    is_error: false,
                },
            ] {
                delegating.agent_event(&turn, event, &mut Vec::new());
            }
            delegating.agent_event(&turn, AgentEvent::Limits(plan_limits()), &mut Vec::new());
            if let Some(thread) = delegating.threads.get_mut(&turn) {
                thread.busy = open.is_none();
                thread.sub = open.map(str::to_owned);
            }
            delegating
        };
        let (delegating, inside) = (delegate(None), delegate(Some("a1")));
        // A helper sent to the background in an earlier turn, still at work after the user wrote again and
        // the agent only sent it a message: the side panel lists it, and its card says it works.
        let helping = {
            let mut helping = panel();
            let session = helping.current.clone().unwrap_or_default();
            let call = |id: &str, name: &str, input: serde_json::Value| {
                AgentEvent::ToolCall(ToolUse {
                    id: id.into(),
                    name: name.into(),
                    input: input.to_string(),
                    ..ToolUse::default()
                })
            };
            let result = |id: &str, output: &str| AgentEvent::ToolResult {
                id: id.into(),
                output: output.into(),
                is_error: false,
            };
            helping.send("Build the billing page in the client panel", false, Vec::new(), &mut Vec::new());
            let helper = serde_json::json!({ "subagent_type": "general-purpose", "description": "Billing helper",
                "prompt": "Build the billing page in apps/my.", "run_in_background": true });
            for event in [
                AgentEvent::Text("I'll give this to a helper, so we can go on meanwhile.".into()),
                call("a1", "Agent", helper),
                result("a1", "Async agent launched successfully.\nagentId: a43531521f07132f1"),
                AgentEvent::Text("The Billing helper is working on it in the background.".into()),
                AgentEvent::TurnEnded { problem: None },
            ] {
                helping.agent_event(&session, event, &mut Vec::new());
            }
            helping.send("Those vertical lines in the bar: can we be more clever?", false, Vec::new(), &mut Vec::new());
            let message = serde_json::json!({ "to": "a43531521f07132f1", "summary": "Add shell bar tweak to billing build",
                "message": "One extra change for your build: remove the hairline before the person." });
            for event in [
                AgentEvent::Text(
                    "The Billing helper is working in the client panel right now, so I'll give it this change too."
                        .into(),
                ),
                call("m1", "SendMessage", message),
                result("m1", "{\"success\":true,\"message\":\"Message queued for delivery to a43531521f07132f1\"}"),
                AgentEvent::Text("I've passed this to the Billing helper.".into()),
                AgentEvent::TurnEnded { problem: None },
                AgentEvent::Activity { id: "a1".into(), text: "Editing CustomerForm.tsx · 40 tool calls".into() },
                AgentEvent::Subagents(vec!["a1".into()]),
                AgentEvent::Background { id: "b1".into(), what: "pnpm test".into(), ended: false },
            ] {
                helping.agent_event(&session, event, &mut Vec::new());
            }
            if let Some(thread) = helping.threads.get_mut(&session) {
                thread.live = true;
            }
            helping
        };
        // A long session's subagents over many turns: the first few of them, all of them, and one of an early
        // turn open in the conversation's place, under the same list.
        let many_agents = |all: bool, open: Option<&str>| {
            let mut many = panel();
            let session = many.current.clone().unwrap_or_default();
            let about = [
                "Map the tokenizer",
                "List the tokenizer tests",
                "Check the error messages",
                "Read the grammar",
                "Find the escape handling",
                "Compare with the old parser",
                "Measure the lexer",
                "Review the string type",
                "Look for dead code",
                "Draft the changelog",
                "Run the fuzzer",
                "Check the docs",
            ];
            for (turn, pair) in about.chunks(2).enumerate() {
                many.send(&format!("Step {}", turn + 1), false, Vec::new(), &mut Vec::new());
                for (at, about) in pair.iter().enumerate() {
                    let id = format!("m{}", turn * 2 + at);
                    let input =
                        serde_json::json!({ "subagent_type": "Explore", "description": about, "prompt": about });
                    let input = input.to_string();
                    let call = ToolUse { id: id.clone(), name: "Agent".into(), input, ..ToolUse::default() };
                    many.agent_event(&session, AgentEvent::ToolCall(call), &mut Vec::new());
                    // The last turn's are at work still; one of an earlier turn failed.
                    if turn < 5 {
                        let ended =
                            AgentEvent::ToolResult { id, output: "Found it.".into(), is_error: turn * 2 + at == 7 };
                        many.agent_event(&session, ended, &mut Vec::new());
                    }
                }
                if turn < 5 {
                    many.agent_event(&session, AgentEvent::TurnEnded { problem: None }, &mut Vec::new());
                }
            }
            if let Some(thread) = many.thread_mut() {
                (thread.all_agents, thread.sub) = (all, open.map(str::to_owned));
            }
            many
        };
        // Claude Code was asked where the plan stands (Fable's week came along), then answered in a new way.
        let mut changed = delegate(None);
        let week = |name: &str, used: f64, label: &str| LimitWindow {
            name: name.into(),
            used,
            resets: unix_now() + STARTS_OVER.1,
            label: label.into(),
        };
        let windows = vec![
            LimitWindow { resets: unix_now() + STARTS_OVER.0, ..week("five_hour", 0.34, "") },
            week("seven_day", 0.82, ""),
            week("seven_day_overage_included", 0.24, "Fable"),
        ];
        let checked = Limits { at: unix_now() - 900, windows, ..Limits::default() };
        let account = Connection::CLAUDE_AGENT;
        changed.limits_checked(account, Ok(PlanCheck::Limits { limits: checked, complete: true }), &mut Vec::new());
        let refused = "control request req_2 failed: Unsupported control request subtype: get_usage";
        changed.limits_checked(account, Err(PlanError::Unknown(refused.into())), &mut Vec::new());
        // A session on Antigravity, whose groups of models have limits of their own; not asked yet; and one too
        // old to say.
        let on_antigravity = |check: Option<Result<Vec<LimitWindow>, PlanError>>| {
            let mut on = delegate(None);
            on.swap_provider("agy", &mut Vec::new());
            let limits = |windows| Limits { at: unix_now() - 60, windows, ..Limits::default() };
            if let Some(check) = check {
                let check = check.map(|windows| PlanCheck::Limits { limits: limits(windows), complete: true });
                on.limits_checked("agy", check, &mut Vec::new());
            }
            on
        };
        let short = |name: &str, used: f64, label: &str, resets: u64| LimitWindow {
            resets: if resets == 0 { 0 } else { unix_now() + resets },
            ..week(name, used, label)
        };
        let quota = on_antigravity(Some(Ok(vec![
            week("seven_day_gemini", 0.46, "Gemini"),
            short("five_hour_gemini", 0.71, "Gemini", STARTS_OVER.0),
            short("seven_day_claude_and_gpt", 0.0, "Claude and GPT", 0),
            short("five_hour_claude_and_gpt", 0.0, "Claude and GPT", 0),
        ])));
        let unasked = on_antigravity(None);
        let old = "Antigravity tells an app its limits since version 1.5.31. This one is 1.5.12.";
        let outdated = on_antigravity(Some(Err(PlanError::Outdated(old.into()))));
        // The agent asks: one question of two, the first answered.
        let mut asked = shell();
        if let Some(thread) = asked.thread_mut() {
            thread.busy = true;
            thread.asks.push(Ask {
                id: "q".into(),
                tool: "AskUserQuestion".into(),
                input: serde_json::json!({ "questions": [
                    { "question": "How strict should the tokenizer be about unknown escapes?", "header": "Escapes", "multiSelect": false,
                      "options": [
                        { "label": "Reject them", "description": "An unknown escape is an error, with its position." },
                        { "label": "Keep them as written", "description": "The backslash and the character both stay in the string." },
                        { "label": "Drop the backslash", "description": "Only the character after it is kept." } ] },
                    { "question": "Which tests should I add?", "header": "Tests", "multiSelect": true,
                      "options": [{ "label": "Unit tests", "description": "" }, { "label": "A fuzz target", "description": "" }] },
                ]}).to_string(),
                ..Ask::default()
            });
        }
        // An MCP server asks: a form of two fields, in its own words, and a page to open.
        let server = |ask: Ask| {
            let mut asking = shell();
            if let Some(thread) = asking.thread_mut() {
                thread.busy = true;
                thread.asks.push(ask);
            }
            asking
        };
        let server_form = server(Ask {
            id: "e1".into(),
            tool: "AskUserQuestion".into(),
            from: "deploy-tools".into(),
            reason: "Before I start the deploy, tell me where it goes.".into(),
            input: serde_json::json!({ "questions": [
                { "question": "Environment", "header": "environment", "multiSelect": false,
                  "options": [{ "label": "Staging", "description": "" }, { "label": "Production", "description": "" }] },
                { "question": "Release notes: one line for the changelog", "header": "notes", "multiSelect": false, "options": [] },
            ]})
            .to_string(),
            ..Ask::default()
        });
        // A question that names a file that is there, a page and a word of code: its words show
        // as a reply's would, and the file and the page are links.
        let licence = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets").join("Inter-LICENSE.txt");
        let names = server(Ask {
            id: "q2".into(),
            tool: "AskUserQuestion".into(),
            input: serde_json::json!({ "questions": [
                { "question": format!("Which licence should the About page show? Open {} to read the one that ships now, or see https://openfontlicense.org for where it is from. For another, name its file under `assets`.", licence.display()),
                  "header": "Licence", "multiSelect": false,
                  "options": [
                    { "label": "The one that ships", "description": "The SIL Open Font License, as the font came with it." },
                    { "label": "A link to it", "description": "One line, and the page it is on." } ] },
            ]})
            .to_string(),
            ..Ask::default()
        });
        // The same question with an answer of the user's own being written: it starts with a
        // digit, and the options' numbers, which are no keys in that line, are not shown.
        let tabs = || {
            Ask {
            id: "q3".into(),
            tool: "AskUserQuestion".into(),
            input: serde_json::json!({ "questions": [
                { "question": "How many spaces should a tab in the source count as?", "header": "Tabs", "multiSelect": false,
                  "options": [
                    { "label": "Four", "description": "As the editor shows them." },
                    { "label": "Eight", "description": "As a terminal does." } ] },
            ]})
            .to_string(),
            ..Ask::default()
        }
        };
        let answered = |answer: &dyn Fn(&mut QuestionForm)| {
            let mut shell = server(tabs());
            if let Some((session, ask)) = shell.facing_ask()
                && shell.asks_question(&session, &ask)
                && let Some(form) = &mut shell.question
            {
                answer(form);
            }
            shell
        };
        let own = answered(&|form| form.insert("2, as the style guide says"));
        // Back at an option, with the words kept; and in the line with nothing written yet, an option picked before.
        let back = answered(&|form| {
            form.insert("2, as the style guide says");
            form.arrow(true);
        });
        let line = answered(&|form| {
            form.arrow(false);
            form.enter_line();
        });
        let server_page = server(Ask {
            id: "e2".into(),
            tool: "a page".into(),
            from: "linear".into(),
            reason: "Sign in to Linear to let me read your issues.".into(),
            summary: "https://linear.app/oauth/authorize?client_id=atroxabot".into(),
            link: "https://linear.app/oauth/authorize?client_id=atroxabot".into(),
            ..Ask::default()
        });
        // A subagent and a command at work in the session's Claude Code: the row under the mouse can stop it.
        let stoppable = || {
            let mut stoppable = delegate(None);
            if let Some(thread) = stoppable.thread_mut() {
                thread.live = true;
            }
            stoppable
        };
        let mut slash = shell();
        slash.composer.editor.insert("/co");
        // The same from the message box in the middle of the page of a session that has not begun.
        let begun = |written: &str| {
            let mut begun = shell();
            begun.current = None;
            begun.composer.editor.insert(written);
            begun
        };
        let mut begins = begun("");
        begins.open_menu(Menu::Model, Rect::new(1000.0, 477.0, 146.0, 30.0));
        // Between turns, Claude Code's guess at the next message waits in the empty message box; a long one is cut.
        let guessing = |guess: &str| {
            let mut guessing = shell();
            if let Some(thread) = guessing.thread_mut() {
                thread.busy = false;
                thread.suggestion = Some(guess.to_owned());
            }
            guessing
        };
        let suggested = guessing("Add a test for an escaped quote at the very end");
        let suggested_long = guessing(
            "Now run the whole test suite, and if anything else fails because of the change, fix that too before you \
             commit the escape handling",
        );
        // An `@` word: the folder's files that match it.
        let mut mention = shell();
        mention.composer.editor.insert("Why does @tok");
        mention.mention_typed(&mut Vec::new());
        let listed = mention.work_folder();
        mention.files_listed(
            &listed,
            ["src/tokenizer.rs", "tests/tokenizer.rs", "docs/tokens.md", "src/parser/expr.rs"].map(String::from).into(),
        );
        // The agent keeps a task list: the side panel shows it, the conversation the task in hand.
        let tasks = || {
            let mut tasks = panel();
            let turn = tasks.current.clone().unwrap_or_default();
            tasks.send("Fix the escape handling and cover it with tests", false, Vec::new(), &mut Vec::new());
            let subjects = [
                ("Read the tokenizer", ""),
                ("Fix the escape branch", ""),
                (
                    "Add a test for escaped quotes and backslashes at the end of a string",
                    "Cover `\\\"` mid-string and a lone backslash before the closing quote.",
                ),
                ("Run the tests", ""),
            ];
            for (number, (subject, description)) in (1..).zip(subjects) {
                let input = serde_json::json!({ "subject": subject, "description": description, "activeForm": format!("{subject}…") });
                let id = format!("t{number}");
                let created = ToolUse {
                    id: id.clone(),
                    name: "TaskCreate".into(),
                    input: input.to_string(),
                    ..ToolUse::default()
                };
                tasks.agent_event(&turn, AgentEvent::ToolCall(created), &mut Vec::new());
                let output = format!("Task #{number} created successfully: {subject}");
                tasks.agent_event(&turn, AgentEvent::ToolResult { id, output, is_error: false }, &mut Vec::new());
            }
            for (id, status) in [("1", "completed"), ("2", "in_progress")] {
                let input = serde_json::json!({ "taskId": id, "status": status }).to_string();
                let updated = ToolUse { id: format!("u{id}"), name: "TaskUpdate".into(), input, ..ToolUse::default() };
                tasks.agent_event(&turn, AgentEvent::ToolCall(updated), &mut Vec::new());
                let done = AgentEvent::ToolResult { id: format!("u{id}"), output: "Updated".into(), is_error: false };
                tasks.agent_event(&turn, done, &mut Vec::new());
            }
            tasks.agent_event(&turn, AgentEvent::Limits(plan_limits()), &mut Vec::new());
            tasks
        };
        // A session's first turn, still at work: what it used so far shows long before it ends.
        let first = || {
            let mut first = panel();
            first.new_session();
            first.send("Fix the escape handling and cover it with tests", false, Vec::new(), &mut Vec::new());
            let turn = first.current.clone().unwrap_or_default();
            let read = ToolUse {
                id: "r1".into(),
                name: "Read".into(),
                input: serde_json::json!({ "file_path": "src/tokenizer.rs" }).to_string(),
                ..ToolUse::default()
            };
            let counted = |input, output, cached| Usage {
                input_tokens: input,
                output_tokens: output,
                cached_tokens: cached,
                cache_write_tokens: 0,
            };
            let so_far = AgentEvent::Spending {
                context: counted(48_200, 310, 46_900),
                turn: vec![Spent {
                    model: "claude-opus-4-8".into(),
                    usage: counted(131_400, 2_840, 96_300),
                    cost: 0.0,
                }],
            };
            for event in [
                AgentEvent::ReplyStarted,
                AgentEvent::Text("I'll read the tokenizer first.".into()),
                AgentEvent::ToolCall(read),
                AgentEvent::ToolResult { id: "r1".into(), output: "…".into(), is_error: false },
                so_far,
            ] {
                first.agent_event(&turn, event, &mut Vec::new());
            }
            first
        };
        // A session that used a lot: what its numbers open into, under the mouse.
        let used = || {
            let mut used = panel();
            let Some(thread) = used.thread_mut() else { return used };
            let call = |name: &str, input: serde_json::Value, failed: bool| {
                Block::Tool(ToolUse {
                    name: name.into(),
                    input: input.to_string(),
                    output: Some(String::new()),
                    is_error: failed,
                    ..ToolUse::default()
                })
            };
            let plain = |name: &str| call(name, serde_json::json!({}), false);
            let mut blocks = vec![call("Skill", serde_json::json!({ "skill": "pdf" }), false)];
            blocks.extend((0..23).map(|n| call("Bash", serde_json::json!({ "command": "cargo test" }), n % 9 == 0)));
            for (name, times) in [("Read", 17), ("Edit", 11), ("Grep", 8), ("mcp__github__create_issue", 3)] {
                blocks.extend((0..times).map(|_| plain(name)));
            }
            blocks.extend(["Glob", "Glob", "WebFetch", "Write"].map(plain));
            let helper = ToolUse {
                name: "Agent".into(),
                input: "{}".into(),
                output: Some(String::new()),
                sub: vec![plain("Read"), plain("Grep"), plain("Grep")],
                ..ToolUse::default()
            };
            blocks.push(Block::Tool(helper));
            let usage = |input, output, cached, written| Usage {
                input_tokens: input,
                output_tokens: output,
                cached_tokens: cached,
                cache_write_tokens: written,
            };
            let reply = |blocks, model: &str, usage, cost| {
                Entry::from(Reply { blocks, model: model.into(), usage, cost, at: unix_now(), ..Reply::default() })
            };
            let asked = |text: &str| Entry::User {
                text: text.into(),
                note: String::new(),
                files: Vec::new(),
                by: atroxabot_core::Sender::default(),
            };
            thread.session.entries.extend([
                asked("Fill in the form in docs/"),
                reply(blocks, "claude-opus-5-5", usage(412_000, 9_600, 361_000, 38_000), 1.42),
                asked("/writing-code tidy the parser"),
                reply(
                    vec![call("Skill", serde_json::json!({ "skill": "fstack-extras:cleanup" }), false)],
                    "claude-haiku-5-5",
                    usage(58_400, 2_100, 51_000, 4_000),
                    0.07,
                ),
            ]);
            let part = |name: &str, tokens: u64| ContextPart::new(name, tokens);
            let made_of = |name: &str, tokens: u64, parts: &[(&str, u64)]| ContextPart {
                parts: parts.iter().map(|(name, tokens)| part(name, *tokens)).collect(),
                ..part(name, tokens)
            };
            let skills = [("fstack:writing-code", 115), ("fstack-extras:cleanup", 98), ("pdf", 120), ("docx", 110)];
            let messages =
                [("Tool results", 21_400), ("Replies", 9_800), ("Tool calls", 3_600), ("Your messages", 1_462)];
            thread.session.window = 200_000;
            thread.session.context = vec![
                part("System prompt", 3_213),
                part("System tools", 10_977),
                made_of("MCP tools", 1_710, &[("github", 1_106), ("docs", 604)]),
                made_of("Memory files", 2_797, &[("parser/CLAUDE.md", 2_190), (".claude/CLAUDE.md", 607)]),
                made_of("Skills", 5_351, &skills),
                made_of("Messages", 36_262, &messages),
                ContextPart { reserved: true, ..part("Autocompact buffer", 33_000) },
            ];
            let lines = [
                ("fstack:writing-code", "Rules for code in any language: types first, the smallest change."),
                ("fstack-extras:cleanup", "Tidies what a change left behind, and checks it still builds."),
                ("pdf", "Read, fill in and put together PDF files."),
            ];
            thread.commands = Some(lines.map(|(name, line)| (name.to_owned(), line.to_owned())).into());
            thread.touch();
            used
        };
        // Messages sent while the agent works wait above the message box: one handed over, one not yet.
        let mut queued = shell();
        let turn = queued.current.clone().unwrap_or_default();
        queued.send("Make the tokenizer test pass", false, Vec::new(), &mut Vec::new());
        let test = serde_json::json!({ "command": "cargo test tokenizer" }).to_string();
        for event in [
            AgentEvent::ReplyStarted,
            AgentEvent::Text("I'll run the failing test first.".into()),
            AgentEvent::ToolCall(ToolUse { id: "q1".into(), name: "Bash".into(), input: test, ..ToolUse::default() }),
        ] {
            queued.agent_event(&turn, event, &mut Vec::new());
        }
        queued.send("Also check the escaped backslash case", false, Vec::new(), &mut Vec::new());
        let failed = AgentEvent::ToolResult { id: "q1".into(), output: "test result: FAILED".into(), is_error: false };
        queued.agent_event(&turn, failed, &mut Vec::new());
        queued.send("And keep the fix to one function, please", false, Vec::new(), &mut Vec::new());
        // A reply that shows pictures on disk: side by side under its words, each as large as fits.
        let mut shown = shell();
        let turn = shown.current.clone().unwrap_or_default();
        shown.send("Show me the app icon, large and small", false, Vec::new(), &mut Vec::new());
        let icon = |size: u32| format!("{}/assets/icon/{size}.png", env!("CARGO_MANIFEST_DIR"));
        let words = format!(
            "Here they are side by side:\n\n![large]({})\n![small]({})\n\nThe small one is shown at its own size.",
            icon(256),
            icon(64)
        );
        for event in [AgentEvent::ReplyStarted, AgentEvent::Text(words), AgentEvent::TurnEnded { problem: None }] {
            shown.agent_event(&turn, event, &mut Vec::new());
        }
        // The account ran out mid-turn: its notice, and the session waiting above the message box to go on.
        let mut spent = shell();
        let turn = spent.current.clone().unwrap_or_default();
        spent.send("Then make the other escape tests pass too", false, Vec::new(), &mut Vec::new());
        let lifts = unix_now() + 3_150;
        let window = LimitWindow { name: "five_hour".into(), used: 1.0, resets: lifts, label: String::new() };
        let refused = Limits {
            at: unix_now(),
            status: "rejected".into(),
            resets: lifts,
            kind: String::new(),
            windows: vec![window],
        };
        for event in [
            AgentEvent::Limits(refused),
            AgentEvent::ReplyStarted,
            AgentEvent::Text("You've hit your limit · resets 7pm (Europe/Amsterdam)".into()),
            AgentEvent::LimitReached,
            // The line is Claude Code's own, and its reply says so, as a real one does.
            AgentEvent::ReplyEnded {
                raw: Vec::new(),
                wire: atroxabot_core::Wire::default(),
                model: atroxabot_core::SYNTHETIC.into(),
                usage: Usage::default(),
                cost: 0.0,
                problem: "You've hit your limit · resets 7pm (Europe/Amsterdam)".into(),
            },
            AgentEvent::TurnEnded { problem: Some("You've hit your limit · resets 7pm (Europe/Amsterdam)".into()) },
        ] {
            spent.agent_event(&turn, event, &mut Vec::new());
        }
        // What a session does when its account runs out, open under its dropdown, with the
        // choice whose line is the longest.
        let mut out_of_limits = shell();
        out_of_limits.config.out_of_limits = Some("switch".to_owned());
        let mut providers = Settings::new(Tab::Providers);
        providers.at_end = true;
        out_of_limits.modal = Some(Modal::Settings(Box::new(providers)));
        out_of_limits.open_menu(Menu::OutOfLimits, Rect::new(916.0, 561.0, 246.0, 32.0));
        let mut diff = panel();
        let file = repository().files.remove(0);
        diff.modal = Some(Modal::Diff(Box::new(DiffView::new(file.clone()))));
        let repo = diff.git.folder.clone();
        diff.git_report(&repo, Report::Diff { path: file.path, text: Ok(DIFF.into()) });
        // All of the work is committed: the commits that wait to be pushed, and what one changed.
        let committed = || {
            let mut shell = panel();
            let clean =
                GitStatus { ahead: 7, files: Vec::new(), unpushed: commits(7), pushed: Vec::new(), ..repository() };
            shell.git.status = Some(clean);
            shell
        };
        let mut all_commits = committed();
        all_commits.git.all_unpushed = true;
        // All of it is pushed: it stays in sight for a day, and what waits on other branches is said.
        let all_pushed = || {
            let mut shell = panel();
            shell.git.status = Some(GitStatus {
                ahead: 0,
                files: Vec::new(),
                unpushed: Vec::new(),
                pushed: commits(7),
                elsewhere: vec![("feature/spans".into(), 2)],
                ..repository()
            });
            shell
        };
        let mut other_branches = all_pushed();
        other_branches.open_menu(Menu::Branch, Rect::new(1120.0, 318.0, 288.0, 36.0));
        // Its branch was merged and deleted on the remote, and work went on; and one with no remote at all.
        let mut dropped = panel();
        dropped.git.status = Some(GitStatus { gone: true, files: Vec::new(), pushed: Vec::new(), ..repository() });
        let mut no_remote = panel();
        no_remote.git.status = Some(GitStatus {
            branch: "main".into(),
            files: Vec::new(),
            pushed: commits(4),
            branches: vec!["main".into()],
            ..GitStatus::default()
        });
        let mut many_commits = panel();
        many_commits.git.all_unpushed = true;
        many_commits.git.status = Some(GitStatus { ahead: 64, unpushed: commits(3), ..repository() });
        let mut commit_diff = committed();
        let commit = commits(1).remove(0);
        commit_diff.modal = Some(Modal::Diff(Box::new(DiffView::of_commit(
            commit.clone(),
            Some("https://github.com/me/parser/commit/9b04e17".into()),
        ))));
        commit_diff.git_report(&repo, Report::Diff { path: commit.hash, text: Ok(DIFF.into()) });
        // A picture of the conversation, opened whole (the app's own icon stands in for one).
        let mut picture = shell();
        let icon = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/icon/256.png");
        picture.modal = Some(Modal::Picture(Box::new(super::picture::Look::new(icon.into()))));
        // And one looked at from near: from its own pixels.
        let near = |near: f32, moved| {
            let mut shell = shell();
            let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/screenshots/tasks.webp");
            shell.modal = Some(Modal::Picture(Box::new(super::picture::Look::from_near(path.into(), near, moved))));
            shell
        };
        let mut autonomy = shell();
        autonomy.modal = Some(Modal::Agent(Box::new(AgentForm::new(autonomy.selected_agent()))));
        autonomy.open_menu(Menu::FormAutonomy, Rect::new(725.0, 472.0, 297.0, 40.0));
        let settings = |tab: Tab| {
            let mut shell = shell();
            shell.modal = Some(Modal::Settings(Box::new(Settings::new(tab))));
            shell
        };
        // The Dictation page of somebody who speaks to the app: a model on disk and loaded, keys, words of their
        // own, a provider that tidies; and the models to choose from, one of them on its way down.
        let speaks = |choosing: bool| {
            let mut shell = settings(Tab::Dictation);
            let speech = &mut shell.config.speech;
            "parakeet-unified-en".clone_into(&mut speech.model);
            "Ctrl+Space".clone_into(&mut speech.shortcut);
            "Ctrl+Alt+V".clone_into(&mut speech.again);
            Connection::CLAUDE_AGENT.clone_into(&mut speech.tidy);
            speech.words = vec![
                OwnWord { word: "AtroxaBot".into(), heard: vec!["a troxa bot".into(), "atrox about".into()] },
                OwnWord { word: "wgpu".into(), heard: Vec::new() },
                OwnWord { word: "@".into(), heard: vec!["at sign".into()] },
                OwnWord { word: String::new(), heard: vec!["you know".into(), "I mean".into()] },
            ];
            shell.speech.find(vec!["parakeet-unified-en"], vec!["Microphone (Yeti Nano)".into()]);
            shell.speech.engine = Engine::Ready { device: "NVIDIA GeForce RTX 4060".into(), graphics: true };
            // It listened here, so the waits are this computer's.
            let device = "NVIDIA GeForce RTX 4060".into();
            let pace = Pace { took: 104, device, spoken: true, ..Pace::default() };
            shell.speech.paces.measured("parakeet-unified-en", pace);
            shell.speech.said.0 = vec![
                Said { text: "Take the parser apart and look at how it reads escapes.".into(), at: unix_now() - 240 },
                Said { text: "Then run the tests of the whole workspace.".into(), at: unix_now() - 3_900 },
            ];
            if choosing {
                shell.speech.fetch("cohere-2", 870_000_000);
                if let Some(Modal::Settings(settings)) = &mut shell.modal {
                    settings.choose_model();
                }
            }
            shell
        };
        // What is written: the user's words, a sign and what is left out; and the card that adds one.
        let written = |adding: bool| {
            let mut shell = speaks(false);
            if let Some(Modal::Settings(settings)) = &mut shell.modal {
                if adding {
                    settings.add(Adding::Word);
                }
                settings.scroll.shift(if adding { 1040.0 } else { 640.0 });
            }
            shell
        };
        let mut speech_language = speaks(false);
        speech_language.open_menu(Menu::SpeechLanguage, Rect::new(1078.0, 241.0, 84.0, 32.0));
        // What becomes of the other programs' sound while the user speaks.
        let mut speech_quiet = speaks(false);
        speech_quiet.open_menu(Menu::SpeechQuiet, Rect::new(1066.0, 685.0, 96.0, 32.0));
        // The user speaks to the message box: what is heard so far, what may still change, and the row
        // that ends it; then the same while it is written down and tidied.
        let speaking = |heard: (&str, &str), phase: u8| {
            let mut shell = shell();
            shell.speak_for_a_picture(heard, phase);
            shell
        };
        // What else can be done with an account, behind its dots.
        let mut behind_dots = settings(Tab::Providers);
        behind_dots.open_menu(Menu::Provided(0), Rect::new(1133.0, 279.0, 28.0, 28.0));
        let mut notify_when = settings(Tab::Notifications);
        notify_when.open_menu(Menu::NotifyWhen, Rect::new(990.0, 249.0, 172.0, 32.0));
        // Updating the app, a click at a time: a newer version is out, comes down, waits for a restart; and a
        // download that could not be saved.
        let updating = |state: Updater| {
            let mut shell = settings(Tab::General);
            shell.updater = state;
            shell
        };
        let newer = || Version::parse("0.2.0").expect("a version");
        let downloading = Updater::Downloading { release: Release::unnamed(newer()), done: 43, size: 100 };
        let unwritable = "AtroxaBot cannot write to the folder it runs from (C:\\Program Files\\AtroxaBot): Access is \
            denied. Install the newest release instead.";
        // Neither Claude Code nor Codex installed: each offers its maker's installer; and while Claude Code's
        // is open in its terminal.
        let uninstalled = |tab: Tab| {
            let mut shell = settings(tab);
            for account in [Connection::CLAUDE_AGENT, "work"] {
                shell.claude_info(account, Err(ClaudeError::NotFound));
            }
            shell.codex_info("codex", Err(CodexError::NotFound), &mut Vec::new());
            shell.acp_info("agy", Err(AcpError::NotFound));
            shell
        };
        // A page at its foot.
        let foot = |mut shell: Shell| {
            if let Some(Modal::Settings(settings)) = &mut shell.modal {
                settings.at_end = true;
            }
            shell
        };
        let mut installing = uninstalled(Tab::Providers);
        installing.installing(Cli::Claude);
        // The close button's choices, open under their dropdown.
        let mut closing = settings(Tab::General);
        closing.open_menu(Menu::Close, Rect::new(967.0, 295.0, 195.0, 32.0));
        // How many cores to keep free, two of them kept already, open under its dropdown.
        let mut cores = settings(Tab::General);
        cores.config.cores_free = 2;
        cores.open_menu(Menu::CoresFree, Rect::new(1090.0, 420.0, 72.0, 32.0));
        // Streaming: the accounts show their plans and no addresses, in the settings and the top bar's menu.
        let mut private = settings(Tab::Providers);
        private.config.streamer = true;
        let mut private_menu = shell();
        private_menu.config.streamer = true;
        private_menu.open_menu(Menu::Provider, Rect::new(1152.0, 47.0, 96.0, 30.0));
        // A conversation full of what should not be streamed, as it is and with streamer mode on: other sessions'
        // names are bars, and what the window finds and the folders it lists are too.
        let streamed = |on: bool| {
            let mut shell = shell();
            shell.config.streamer = on;
            if let Some(thread) = shell.thread_mut() {
                let key = format!("sk-ant-api03-{}", "a1B2c3D4e5".repeat(4));
                let said = format!(
                    "Deployed as **ada@example.com** from `C:\\Users\\ada\\code\\parser` to 93.184.216.34.\n\n\
                     ```sh\nexport ANTHROPIC_API_KEY={key}\nexport PORT=8080\ncd /home/ada/parser\n\
                     psql postgres://ada:hunter2@db/app\n```\n\n| Who | Where |\n|---|---|\n\
                     | bob@example.org | `/Users/bob/parser` |\n\nThe dev server stays on 127.0.0.1:3000."
                );
                thread.session.prompt("Deploy it, and mail ada@example.com when it is up.", "");
                for event in [AgentEvent::ReplyStarted, AgentEvent::Text(said)] {
                    thread.session.apply(&event);
                }
            }
            shell
        };
        let mut streamed_folders = streamed(true);
        streamed_folders.open_menu(Menu::Folder, Rect::new(1000.0, 47.0, 96.0, 30.0));
        let mut streamed_search = streamed(true);
        streamed_search.modal = Some(Modal::Spotlight(Box::default()));
        let mut streamed_settings = streamed(true);
        streamed_settings.modal = Some(Modal::Settings(Box::new(Settings::new(Tab::General))));
        let adding = |tab: Tab, what: Adding| {
            let mut shell = shell();
            let mut settings = Settings::new(tab);
            settings.add(what);
            shell.modal = Some(Modal::Settings(Box::new(settings)));
            shell
        };
        // Only Claude Code installed, and no account of Codex, Antigravity or Grok: their installers are offered,
        // and nothing can be added to them yet.
        let fresh = |tab: Tab| {
            let mut shell = settings(tab);
            shell.config.connections.retain(|account| account.kind == ConnectionKind::ClaudeAgent);
            for account in ["codex", "agy", "grok"] {
                shell.forget_account(account);
            }
            let found = [(Cli::Claude, true), (Cli::Codex, false), (Cli::Antigravity, false), (Cli::Grok, false)];
            shell.tools_found(found, &mut Vec::new());
            shell
        };
        // Codex installed and without an account: which one to add, the terminal's or one kept apart.
        let mut pick = adding(Tab::Providers, Adding::PickAccount(ConnectionKind::Codex));
        pick.config.connections.retain(|account| account.kind != ConnectionKind::Codex);
        pick.forget_account("codex");
        let found = [(Cli::Claude, true), (Cli::Codex, true), (Cli::Antigravity, true), (Cli::Grok, true)];
        pick.tools_found(found, &mut Vec::new());
        // The skills: two installed (one with an update), Anthropic's repository read, another being read.
        let skilled = |open: Option<usize>| {
            let mut shell = shell();
            let anthropic = skills::Record::default().repositories[0].clone();
            let mine = Source::parse("acme/agent-skills").unwrap_or_else(|_| anthropic.clone());
            let skill = |name: &str, description: &str, digest: &str| Skill {
                name: name.into(),
                description: description.into(),
                path: format!("skills/{name}"),
                digest: digest.into(),
                ..Skill::default()
            };
            let pdf = "Read, fill, merge and split PDF files, and extract their text and tables.";
            let notes = "Write release notes from the commits since the last tag, grouped by area.";
            shell.skills.installed = vec![skill("pdf", pdf, "1"), skill("release-notes", notes, "7")];
            let origin = |source: &Source, name: &str, digest: &str| Origin {
                source: source.clone(),
                path: format!("skills/{name}"),
                digest: digest.into(),
            };
            shell.skills.record.repositories.push(mine.clone());
            shell.skills.record.installed.insert("pdf".into(), origin(&anthropic, "pdf", "1"));
            shell.skills.record.installed.insert("release-notes".into(), origin(&mine, "release-notes", "7"));
            let documents = Group {
                name: "document-skills".into(),
                description: "Create, edit and analyse Word documents, spreadsheets, presentations and PDFs.".into(),
                skills: vec![
                    skill("pdf", pdf, "2"),
                    skill("docx", "Create and edit Word documents, with tracked changes and comments.", "3"),
                    skill("xlsx", "Build spreadsheets with formulas, formatting and charts.", "4"),
                ],
            };
            let examples = Group {
                name: "example-skills".into(),
                description: "Skills that show what a skill can do: design, testing, building tools.".into(),
                skills: vec![
                    skill("frontend-design", "Design distinctive, production-grade web interfaces.", "5"),
                    skill("mcp-builder", "Build MCP servers that give agents well-designed tools.", "6"),
                ],
            };
            let elsewhere = Elsewhere {
                name: "release-tools".into(),
                description: "Changelogs and version bumps.".into(),
                source: mine.clone(),
            };
            let catalog = Catalog {
                name: "anthropic-agent-skills".into(),
                groups: vec![documents, examples],
                elsewhere: vec![elsewhere],
            };
            shell.skills.catalogs.insert(anthropic.clone(), Fetched::Ready(Box::new(catalog)));
            shell.skills.catalogs.insert(mine, Fetched::Loading);
            let mut settings = Settings::new(Tab::Skills);
            if open.is_some() {
                settings.open_skills(anthropic);
            }
            shell.modal = Some(Modal::Settings(Box::new(settings)));
            shell
        };
        // Both installed skills have an update: one button takes them all.
        let mut behind = skilled(None);
        if let Ok(mine) = Source::parse("acme/agent-skills") {
            let newer = Skill {
                name: "release-notes".into(),
                path: "skills/release-notes".into(),
                digest: "8".into(),
                ..Skill::default()
            };
            let catalog = Catalog {
                name: "acme-agent-skills".into(),
                groups: vec![Group { skills: vec![newer], ..Group::default() }],
                ..Catalog::default()
            };
            behind.skills.catalogs.insert(mine, Fetched::Ready(Box::new(catalog)));
        }
        // The MCP servers, with what each Claude account brings: its connectors, connected or to connect.
        let mut connected = settings(Tab::Integrations);
        let server = |name: &str, status: &str, source: &str, tools: usize, error: &str| ClaudeMcpServer {
            name: name.into(),
            status: status.into(),
            source: source.into(),
            error: error.into(),
            tools,
        };
        let servers = vec![
            server("claude.ai Fish.Audio", "connected", "claudeai", 53, ""),
            server("claude.ai Claude Docs", "connected", "claudeai", 8, ""),
            server("playwright", "failed", "user", 0, "spawn npx ENOENT"),
            server("claude.ai Gmail", "needs-auth", "claudeai", 0, ""),
            server("claude.ai Google Drive", "needs-auth", "claudeai", 0, ""),
            server("claude.ai Slack", "needs-auth", "claudeai", 0, ""),
            server("claude.ai Linear", "needs-auth", "claudeai", 0, ""),
        ];
        let accounts: Vec<String> = connected
            .config
            .all_connections()
            .into_iter()
            .filter(|connection| connection.kind == ConnectionKind::ClaudeAgent)
            .map(|connection| connection.id)
            .collect();
        for (index, id) in accounts.into_iter().enumerate() {
            let known = if index == 0 {
                super::Connectors::Ready(servers.clone())
            } else {
                super::Connectors::Ready(vec![server("claude.ai Gmail", "connected", "claudeai", 12, "")])
            };
            connected.connectors.insert(id, known);
        }
        // A session in a worktree of its own: its folder menu, its side panel, and the settings' list of
        // what is on disk, with a folder left behind by a session that is gone.
        let in_worktree = || {
            let mut shell = panel();
            let worktree = Worktree {
                repo: "C:\\code\\parser".into(),
                path: "C:\\Users\\me\\.atroxabot\\worktrees\\parser-18e6a58ab5fe8230".into(),
                branch: "atroxabot/the-tokenizer-test-fails-8230".into(),
                base: "main".into(),
                start: "3f1c2aa".into(),
            };
            let session = shell.current.clone().unwrap_or_default();
            shell.worktree_ready(&session, &worktree, &worktree.path, &mut Vec::new());
            shell.git.folder = shell.work_folder();
            shell.git.status =
                Some(GitStatus { branch: worktree.branch.clone(), upstream: String::new(), ..repository() });
            let stands = worktree::State {
                exists: true,
                branch: worktree.branch.clone(),
                changes: 3,
                unmerged: 2,
                landed: false,
            };
            let orphan = worktree::Orphan {
                path: "C:\\Users\\me\\.atroxabot\\worktrees\\website-18e5f0c2aa91d4e0".into(),
                repo: "C:\\code\\website".into(),
                branch: "atroxabot/new-landing-page-d4e0".into(),
                changes: 4,
            };
            let sizes = vec![(worktree.path.clone(), 2_900_000_000), (orphan.path.clone(), 412_000_000)];
            let swept = worktree::Swept {
                states: vec![(session, stands)],
                orphans: vec![orphan],
                ..worktree::Swept::default()
            };
            shell.worktree_report(worktree::Report::Swept(swept), &mut Vec::new());
            shell.worktree_report(worktree::Report::Sizes(sizes), &mut Vec::new());
            shell
        };
        let mut worktree_menu = in_worktree();
        worktree_menu.open_menu(Menu::Folder, Rect::new(934.0, 47.0, 98.0, 30.0));
        let mut worktrees = in_worktree();
        worktrees.config.panel = false;
        worktrees.modal = Some(Modal::Settings(Box::new(Settings::new(Tab::Sessions))));
        // An agent on a Codex account: its models, each with the efforts Codex lists for it.
        let mut codex_models = shell();
        let on_codex = Agent {
            connection: "codex".into(),
            model: String::new(),
            effort: String::new(),
            ..codex_models.agents[0].clone()
        };
        codex_models.update_agent(on_codex, &mut Vec::new());
        if let Some(thread) = codex_models.thread_mut() {
            thread.session.provider.clear();
        }
        codex_models.open_menu(Menu::Model, Rect::new(474.0, 836.0, 150.0, 30.0));
        let mut editor = shell();
        editor.modal = Some(Modal::Agent(Box::new(AgentForm::new(editor.selected_agent()))));
        // Delete clicked once: the button says what goes with the agent.
        let mut leaving = shell();
        let mut form = AgentForm::new(leaving.selected_agent());
        form.confirm = true;
        leaving.modal = Some(Modal::Agent(Box::new(form)));
        // A session's delete button, armed, at the most it ever has to say: uncommitted changes in its
        // worktree go with it, and its agent's notes on the project, where it is the agent's last session.
        let mut armed = shell();
        armed.confirm_delete = armed.current.clone();
        let dirty = atroxabot_core::worktree::State { exists: true, changes: 12, ..Default::default() };
        armed.worktrees.insert(armed.current.clone().unwrap_or_default(), dirty);
        let mut call = shell();
        call.call = Some(CallView {
            session: call.current.clone().unwrap_or_default(),
            state: CallState::Speaking,
            input: 0.0,
            output: 0.7,
            heard: "Can you check why the parser test fails?".into(),
            announced: true,
            hold: false,
            muted: false,
            here: false,
        });
        // Edits in the conversation: how many lines each changed on its row, one opened to its lines and
        // one that failed opened to why. Its context is large: the side panel says how long it stays cached.
        let edits = |cached: bool| {
            let mut edits = panel();
            let turn = edits.current.clone().unwrap_or_default();
            edits.send("Fix the escape handling and cover it with a test", false, Vec::new(), &mut Vec::new());
            let file = "C:\\code\\parser\\src\\tokenizer.rs";
            let edit = serde_json::json!({
                "file_path": file,
                "old_string": "            '\\\\' => {\n                self.advance();\n                self.push(Token::Escape);\n            }",
                "new_string": "            '\\\\' => {\n                // Keep the character the backslash escapes: it is part of the string.\n                let escaped = self.advance();\n                self.push(Token::Escape(escaped));\n            }",
            });
            let test = serde_json::json!({
                "file_path": "C:\\code\\parser\\tests\\escapes.rs",
                "content": "use parser::tokenize;\n\n#[test]\nfn a_backslash_keeps_what_it_escapes() {\n    assert_eq!(tokenize(r#\"\\\"\"#).len(), 1);\n}\n",
            });
            let missing =
                serde_json::json!({ "file_path": file, "old_string": "fn skip_escape(", "new_string": "fn escape(" });
            let call = |id: &str, name: &str, input: &serde_json::Value| {
                AgentEvent::ToolCall(ToolUse {
                    id: id.into(),
                    name: name.into(),
                    input: input.to_string(),
                    ..ToolUse::default()
                })
            };
            let done = |id: &str, output: &str, is_error: bool| AgentEvent::ToolResult {
                id: id.into(),
                output: output.into(),
                is_error,
            };
            let ended = AgentEvent::ReplyEnded {
                raw: Vec::new(),
                wire: atroxabot_core::Wire::Messages,
                model: "claude-opus-5-5".into(),
                usage: Usage { input_tokens: 412_300, output_tokens: 900, cached_tokens: 400_000, ..Usage::default() },
                cost: 0.0,
                problem: String::new(),
            };
            for event in [
                AgentEvent::ReplyStarted,
                AgentEvent::Text(
                    "The escape branch drops the character after the backslash. I'll keep it, and add a test.".into(),
                ),
                call("e1", "Edit", &edit),
                done("e1", "The file C:\\code\\parser\\src\\tokenizer.rs has been updated successfully.", false),
                call("w1", "Write", &test),
                done("w1", "File created successfully.", false),
                call("e2", "Edit", &missing),
                done("e2", "String to replace not found in file.\nString: fn skip_escape(", true),
                AgentEvent::Text(
                    "The helper I meant to rename is gone already, so there is nothing more to change.".into(),
                ),
                ended,
                AgentEvent::Window(1_000_000),
                AgentEvent::Cached(if cached { unix_now() + 38 * 60 - 5 } else { unix_now() - 60 }),
                AgentEvent::TurnEnded { problem: None },
            ] {
                edits.agent_event(&turn, event, &mut Vec::new());
            }
            if let Some(thread) = edits.thread_mut() {
                let reply = thread.session.entries.len() - 1;
                thread.open_block(reply, 1);
                thread.open_block(reply, 3);
            }
            edits
        };
        // What the agent did to pull requests, as cards in the conversation: opened, opened as a draft,
        // merged, closed, opened and merged in one go, and merged by its branch's name. The second
        // message went with another model, which a line says.
        let pulls = || {
            let mut pulls = shell();
            let turn = pulls.current.clone().unwrap_or_default();
            let ran = |id: &str, command: &str, printed: &str| {
                let input = serde_json::json!({ "command": command }).to_string();
                let call = ToolUse { id: id.into(), name: "Bash".into(), input, ..ToolUse::default() };
                [
                    AgentEvent::ToolCall(call),
                    AgentEvent::ToolResult { id: id.into(), output: printed.into(), is_error: false },
                ]
            };
            let said = |text: &str| AgentEvent::Text(text.into());
            let mut events = vec![AgentEvent::ReplyStarted, said("Pushed the branch and opened both.")];
            events.extend(ran(
                "p1",
                "git push -u origin fix/escapes && gh pr create --title \"Keep the character a backslash escapes\" --body \"$(cat notes.md)\"",
                "https://github.com/acme/parser/pull/128\n",
            ));
            events.extend(ran(
                "p2",
                "gh pr create --draft --title 'Cover escapes in the fuzz target' --body 'Follows #128.'",
                "https://github.com/acme/parser/pull/129\n",
            ));
            events.push(AgentEvent::TurnEnded { problem: None });
            pulls.send(
                "Open a pull request for the fix, and a draft for the fuzzing follow-up",
                false,
                Vec::new(),
                &mut Vec::new(),
            );
            for event in events {
                pulls.agent_event(&turn, event, &mut Vec::new());
            }
            pulls.choose(Menu::Model, "sonnet", &mut Vec::new());
            pulls.send("The checks are green: merge the fix and drop the draft", false, Vec::new(), &mut Vec::new());
            let mut events = vec![AgentEvent::ReplyStarted];
            events.extend(ran("p3", "gh pr merge 128 --squash --delete-branch", ""));
            events.extend(ran("p4", "gh pr close 129 --comment 'Folded into the fuzzing work.'", ""));
            // Opened and merged by one command, which names none; and one named by its branch, of
            // which only GitHub could say more.
            events.extend(ran(
                "p5",
                "git commit -qam 'Say which escape was kept' && git push -qu origin docs/escapes\ngh pr create --title 'Say which escape was kept' --body 'A line in the guide.' | head -1\ngh pr merge --squash --delete-branch 2>&1 | tail -1",
                "https://github.com/acme/parser/pull/130\n",
            ));
            events.extend(ran("p6", "gh pr merge chore/fuzz-seeds --squash", ""));
            events.push(said("Merged the fix and closed the draft."));
            events.push(AgentEvent::TurnEnded { problem: None });
            for event in events {
                pulls.agent_event(&turn, event, &mut Vec::new());
            }
            pulls
        };
        // A reply that draws: a diagram in the conversation, one line of which was not understood.
        let drawing = |source: &str| {
            let mut drawing = shell();
            let turn = drawing.current.clone().unwrap_or_default();
            drawing.send("Draw how a request gets its answer", false, Vec::new(), &mut Vec::new());
            let reply = format!(
                "A request is answered from the cache when it can be:\n\n```mermaid\n{source}\n```\n\nOnly a miss reaches the database."
            );
            for event in [AgentEvent::ReplyStarted, AgentEvent::Text(reply), AgentEvent::TurnEnded { problem: None }] {
                drawing.agent_event(&turn, event, &mut Vec::new());
            }
            drawing
        };
        let mut drawn_large = shell();
        drawn_large.modal = Some(Modal::Diagram(Box::new(super::chart::Chart::new(DIAGRAM.to_owned()))));
        // A fork of the session, from its last reply: a line says where it came from, and the sidebar marks it.
        // A task sent to the background ended: what it was is a whole command, on a line of the conversation.
        let noted = || {
            let mut noted = shell();
            if let Some(thread) = noted.thread_mut() {
                let ended = "A background task finished: gh run watch 49304225991 --interval 30 --exit-status > \
                             /tmp/parser/ci_watch.txt 2>&1; echo \"exit=$?\" >> /tmp/parser/ci_watch.txt";
                thread.session.entries.push(atroxabot_core::Entry::Note { text: ended.into() });
            }
            noted
        };
        let forked = || {
            let mut forked = shell();
            let last = forked.thread().map_or(0, |thread| thread.session.entries.len().saturating_sub(1));
            forked.fork(super::thread::Cut::After(last), &mut Vec::new());
            forked
        };
        let screens = vec![
            ("first-run", Shell::new(Config::default(), Vec::new(), Vec::new())),
            ("session", shell()),
            ("session-no-voice", {
                // Without a voice provider's key there is no phone in the top bar.
                let mut mute = shell();
                mute.config.voice = VoiceSettings::default();
                mute
            }),
            ("welcome", welcome),
            ("find", {
                // The bar that finds text in the conversation, at its second match.
                let mut finding = shell();
                if let Some(thread) = finding.thread_mut() {
                    thread.open_find("escape", true, false);
                }
                finding
            }),
            ("approval", approval("")),
            ("approval-kind", codex_asks),
            ("approval-reason", approval("Only the parser crate: the rest takes ten minutes")),
            ("menu-model", model),
            ("menu-model-every", every_models()),
            ("menu-folder", folder),
            ("menu-provider", provider),
            ("spotlight", spotlight),
            ("spotlight-typed", searching),
            ("stats", stats),
            ("stats-providers", further),
            ("stats-loading", loading),
            ("panel", panel()),
            ("panel-pushed", all_pushed()),
            ("panel-branches", other_branches),
            ("panel-dropped", dropped),
            ("panel-no-remote", no_remote),
            ("panel-no-git", plain),
            ("panel-pull-open", on_pull(PullState::Open)),
            ("panel-pull-draft", on_pull(PullState::Draft)),
            ("panel-pull-merged", on_pull(PullState::Merged)),
            ("panel-balance", on_deepseek(Ok(dollars()), QUIET)),
            ("panel-balance-peak", on_deepseek(Ok(two), PEAK)),
            ("panel-balance-empty", on_deepseek(Ok(gone), QUIET)),
            ("panel-balance-unknown", on_deepseek(Err("The provider could not be reached.".into()), QUIET)),
            ("menu-model-deepseek", deepseek_models),
            ("subagents", delegating),
            ("subagents-earlier", helping),
            ("subagents-many", many_agents(false, None)),
            ("subagents-many-open", many_agents(false, Some("m7"))),
            ("subagents-many-all", many_agents(true, None)),
            ("plan-changed", changed),
            ("plan-antigravity", quota),
            ("plan-antigravity-unasked", unasked),
            ("plan-antigravity-old", outdated),
            ("subagent-open", inside),
            ("question", asked),
            ("question-names", names),
            ("question-own", own),
            ("question-back", back),
            ("question-line", line),
            ("server-form", server_form),
            ("server-page", server_page),
            ("slash", slash),
            ("welcome-slash", begun("/co")),
            ("welcome-long", begun(&"One line of it.\n".repeat(12))),
            ("welcome-model", begins),
            ("mention", mention),
            ("tasks", tasks()),
            ("panel-first-turn", first()),
            ("queued", queued),
            ("limit-wait", spent),
            ("menu-out-of-limits", out_of_limits),
            ("menu-provided", behind_dots),
            ("menu-branch", branch),
            ("diff", diff),
            ("diff-commit", commit_diff),
            ("panel-committed", committed()),
            ("panel-committed-all", all_commits),
            ("panel-committed-older", many_commits),
            ("picture", picture),
            ("picture-near", near(1.0, (200.0, 100.0))),
            ("picture-between", near(0.7, (0.0, 0.0))),
            ("picture-pixels", near(5.0, (0.0, 0.0))),
            ("reply-pictures", shown),
            ("menu-autonomy", autonomy),
            ("settings-general", settings(Tab::General)),
            ("settings-appearance", settings(Tab::Appearance)),
            ("settings-sessions", settings(Tab::Sessions)),
            ("settings-calls", settings(Tab::Calls)),
            ("menu-close", closing),
            ("menu-cores", cores),
            ("suggestion", suggested),
            ("suggestion-long", suggested_long),
            ("update-available", updating(Updater::Available(Release::unnamed(newer())))),
            ("update-downloading", updating(downloading)),
            ("update-ready", updating(Updater::Ready(Staged::nowhere(newer())))),
            ("update-failed", updating(Updater::Failed(unwritable.into()))),
            ("settings-providers", settings(Tab::Providers)),
            ("settings-providers-private", private),
            ("settings-providers-missing", uninstalled(Tab::Providers)),
            ("settings-providers-installing", installing),
            ("menu-provider-private", private_menu),
            ("streamer-off", streamed(false)),
            ("streamer-on", streamed(true)),
            ("streamer-folders", streamed_folders),
            ("streamer-spotlight", streamed_search),
            ("streamer-settings", streamed_settings),
            ("settings-dictation", settings(Tab::Dictation)),
            ("settings-dictation-speaking", speaks(false)),
            ("settings-dictation-foot", foot(speaks(false))),
            ("settings-dictation-words", written(false)),
            ("settings-dictation-word", written(true)),
            ("settings-dictation-models", speaks(true)),
            ("menu-speech-language", speech_language),
            ("menu-speech-quiet", speech_quiet),
            ("speaking", speaking(("Take the parser apart and", " look at how it"), 0)),
            ("speaking-nothing-yet", speaking(("", ""), 0)),
            ("speaking-writing", speaking(("Take the parser apart and look at how it reads escapes.", ""), 1)),
            ("speaking-tidying", speaking(("", "Take the parser apart and look at how it reads escapes."), 2)),
            ("settings-notifications", settings(Tab::Notifications)),
            ("menu-notify-when", notify_when),
            ("settings-notifications-foot", foot(settings(Tab::Notifications))),
            ("settings-integrations", connected),
            ("settings-skills", skilled(None)),
            ("skills-repository", skilled(Some(0))),
            ("settings-skills-updates", behind),
            ("add-provider", adding(Tab::Providers, Adding::PickProvider)),
            ("add-provider-pick", foot(adding(Tab::Providers, Adding::PickProvider))),
            ("add-provider-key", adding(Tab::Providers, Adding::Provider(super::providers::preset("OpenRouter")))),
            ("add-account", adding(Tab::Providers, Adding::Account(ConnectionKind::ClaudeAgent))),
            ("add-codex-account", adding(Tab::Providers, Adding::Account(ConnectionKind::Codex))),
            ("add-account-pick", pick),
            ("settings-providers-fresh", fresh(Tab::Providers)),
            // The foot of the providers: the Antigravity accounts, as they are, while one is added and without
            // Antigravity installed.
            ("settings-providers-end", foot(settings(Tab::Providers))),
            ("add-antigravity-account", foot(adding(Tab::Providers, Adding::Account(ConnectionKind::Antigravity)))),
            ("add-grok-account", foot(adding(Tab::Providers, Adding::Account(ConnectionKind::Grok)))),
            ("settings-providers-end-missing", foot(uninstalled(Tab::Providers))),
            ("settings-sessions-worktrees", worktrees),
            ("menu-folder-worktree", worktree_menu),
            ("panel-worktree", in_worktree()),
            ("menu-model-codex", codex_models),
            ("add-voice", adding(Tab::Calls, Adding::Voice(1))),
            ("add-mcp", adding(Tab::Integrations, Adding::Mcp(false))),
            ("agent", editor),
            ("agent-delete", leaving),
            ("session-delete", armed),
            ("call", call),
            ("edits", edits(true)),
            ("edits-cache-cold", edits(false)),
            ("pulls", pulls()),
            ("diagram", drawing(DIAGRAM)),
            ("diagram-left-out", drawing(&format!("{DIAGRAM}\n    this line says nothing"))),
            ("diagram-open", drawn_large),
            ("forked", forked()),
            ("note-long", noted()),
        ];
        // Tooltips: the mouse rests on a row of the side panel (which starts at x 1112).
        let hovered = vec![
            ("menu-model-more", every_models(), (640.0, 726.0)),
            ("tip-task", tasks(), (1200.0, 313.0)),
            ("tip-context", used(), (1180.0, 90.0)),
            ("tip-tokens", used(), (1180.0, 128.0)),
            ("tip-tools", used(), (1180.0, 176.0)),
            ("tip-skills", used(), (1180.0, 200.0)),
            ("tip-cost", used(), (1180.0, 224.0)),
            ("tip-balance", on_deepseek(Ok(dollars()), QUIET), (1180.0, 282.0)),
            ("tip-balance-peak", on_deepseek(Ok(dollars()), PEAK), (1180.0, 306.0)),
            ("tip-commit", committed(), (1200.0, COMMIT_ROW)),
            // On the way to a pushed commit's page: it stands where its age did.
            ("panel-pushed-over", all_pushed(), (1408.0, 539.0)),
            ("stop-subagent", stoppable(), (1200.0, STOP_ROWS.0)),
            ("stop-background", stoppable(), (1200.0, STOP_ROWS.1)),
            // On the words of a note that was cut: all it says.
            ("tip-note", noted(), (846.0, 747.0)),
        ];
        let screens = screens.into_iter().map(|(name, shell)| (name, shell, (-1.0, -1.0))).chain(hovered);
        for (name, mut shell, mouse) in screens {
            save(&mut gpu, &fonts, scheme, (&dir, name), &mut shell, mouse);
        }
        // The pill over other programs: listening with words, without, working, words that take their time,
        // and what became of it.
        let floating = [
            Pill { levels: (0..40u8).map(|at| (f32::from(at) * 0.7).sin().abs() * 0.8).collect(), ..Pill::default() },
            Pill {
                levels: (0..40u8).map(|at| (f32::from(at) * 0.9).sin().abs()).collect(),
                sure: "Take the parser apart and".into(),
                guess: " look at how it".into(),
                ..Pill::default()
            },
            Pill { mode: Mode::Working, on_its_way: 0.4, hint: "Tidying".into(), ..Pill::default() },
            Pill {
                mode: Mode::Working,
                on_its_way: 0.7,
                hint: "Getting the model ready, Esc to cancel".into(),
                ..Pill::default()
            },
            Pill { mode: Mode::Done, hint: "Copied: press Ctrl+V.".into(), ..Pill::default() },
            Pill {
                mode: Mode::Problem,
                hint: "Copied: press Ctrl+V. The program you type in runs as administrator, which AtroxaBot does not."
                    .into(),
                ..Pill::default()
            },
        ];
        let pixels = frame(&mut gpu, &fonts, scheme, (-1.0, -1.0), &mut |p, _, view| {
            for (row, pill) in floating.iter().enumerate() {
                let canvas = Rect::new(view.x + 40.0, view.y + 60.0 + row as f32 * 130.0, 700.0, 128.0);
                crate::pill::draw(p, pill, canvas, 0.0);
            }
        });
        write_png(&dir.join(format!("pill-{}.png", scheme.key())), pixel_size(), &pixels);
        let mut small = shell();
        small.current = None;
        let pixels = frame(&mut gpu, &fonts, scheme, (-1.0, -1.0), &mut |p, ui, view| {
            small.draw(p, ui, Rect::new(view.x, view.y, 820.0, 560.0), scheme, &mut Vec::new());
        });
        write_png(&dir.join(format!("welcome-narrow-{}.png", scheme.key())), pixel_size(), &pixels);
        // The smallest window: no room beside the session, so the side panel floats over it.
        let mut narrow = panel();
        let pixels = frame(&mut gpu, &fonts, scheme, (-1.0, -1.0), &mut |p, ui, view| {
            narrow.draw(p, ui, Rect::new(view.x, view.y, 820.0, 560.0), scheme, &mut Vec::new());
        });
        write_png(&dir.join(format!("panel-narrow-{}.png", scheme.key())), pixel_size(), &pixels);
        // The settings in the smallest window: the page scrolls, the list of pages stays whole.
        let mut small = settings(Tab::Providers);
        let pixels = frame(&mut gpu, &fonts, scheme, (-1.0, -1.0), &mut |p, ui, view| {
            small.draw(p, ui, Rect::new(view.x, view.y, 820.0, 560.0), scheme, &mut Vec::new());
        });
        write_png(&dir.join(format!("settings-narrow-{}.png", scheme.key())), pixel_size(), &pixels);
        // There, with tasks too, it is taller than the window: scrolled down to its end.
        let mut scrolled = tasks();
        let mut draw = |shell: &mut Shell| {
            frame(&mut gpu, &fonts, scheme, (-1.0, -1.0), &mut |p, ui, view| {
                shell.draw(p, ui, Rect::new(view.x, view.y, 820.0, 560.0), scheme, &mut Vec::new());
            })
        };
        draw(&mut scrolled);
        scrolled.panel_scroll.nudge(f32::MAX);
        scrolled.panel_scroll.settle();
        let pixels = draw(&mut scrolled);
        write_png(&dir.join(format!("panel-scrolled-{}.png", scheme.key())), pixel_size(), &pixels);
    }
}

/// The scenes of an agent's lead, which `lead_scenes.rs` makes.
#[test]
#[ignore = "draws on the GPU; run by hand to look at the design"]
fn snapshots_of_the_lead() {
    let Some(dir) = std::env::var_os("ATROXABOT_SNAPSHOTS").map(PathBuf::from) else { return };
    let Some(mut gpu) = Offscreen::new() else { return };
    std::fs::create_dir_all(&dir).expect("snapshot folder");
    let fonts = Fonts::load();
    for scheme in Scheme::ALL.into_iter().filter(|scheme| asked_for("ATROXABOT_SNAPSHOT_THEMES", scheme.key())) {
        for (name, mut shell, mouse) in super::lead_scenes::scenes() {
            save(&mut gpu, &fonts, scheme, (&dir, name), &mut shell, mouse);
        }
    }
}

/// The user speaks to a text box that is not the message box: `place_scenes.rs` makes the scenes.
#[test]
#[ignore = "draws on the GPU; run by hand to look at the design"]
fn snapshots_of_speaking() {
    let Some(dir) = std::env::var_os("ATROXABOT_SNAPSHOTS").map(PathBuf::from) else { return };
    let Some(mut gpu) = Offscreen::new() else { return };
    std::fs::create_dir_all(&dir).expect("snapshot folder");
    let fonts = Fonts::load();
    for scheme in Scheme::ALL.into_iter().filter(|scheme| asked_for("ATROXABOT_SNAPSHOT_THEMES", scheme.key())) {
        for (name, mut shell) in super::place_scenes::scenes() {
            save(&mut gpu, &fonts, scheme, (&dir, name), &mut shell, (-1.0, -1.0));
        }
    }
}

/// Draws the scene `name` with the mouse at `mouse`, and saves it in `dir`.
fn save(
    gpu: &mut Offscreen,
    fonts: &Fonts,
    scheme: Scheme,
    (dir, name): (&Path, &str),
    shell: &mut Shell,
    mouse: (f32, f32),
) {
    if !asked_for("ATROXABOT_SNAPSHOT_SCENES", name) {
        return;
    }
    settle(shell);
    let pixels = frame(gpu, fonts, scheme, mouse, &mut |p, ui, view| {
        shell.draw(p, ui, view, scheme, &mut Vec::new());
    });
    write_png(&dir.join(format!("{name}-{}.png", scheme.key())), pixel_size(), &pixels);
}

/// A diff as git prints it.
const DIFF: &str = "diff --git a/src/tokenizer.rs b/src/tokenizer.rs\nindex 3f1c2aa..9b04e17 100644\n--- a/src/tokenizer.rs\n+++ b/src/tokenizer.rs\n\
@@ -38,9 +38,12 @@ impl Tokenizer<'_> {\n         while let Some(c) = self.peek() {\n             match c {\n\
-                '\\\\' => {\n-                    self.pos += 1;\n-                }\n\
+                '\\\\' => {\n+                    // Skip the escaped character too.\n+                    self.pos += 2;\n+                    continue;\n+                }\n\
                 '\"' => break,\n                 _ => self.pos += 1,\n             }\n         }\n\
@@ -71,6 +74,13 @@ mod tests {\n         assert_eq!(tokens(\"a b\"), [\"a\", \"b\"]);\n     }\n\
+\n+    #[test]\n+    fn escaped_quotes_stay_inside_the_string() {\n+        assert_eq!(tokens(r#\"\"a\\\\\"b\"\"#).len(), 1);\n+    }\n }\n";

/// Where the second commit of the side panel's list is drawn, for the mouse to rest on it.
const COMMIT_ROW: f32 = 548.0;

/// A diagram an agent drew.
const DIAGRAM: &str = "flowchart LR
    client([Browser]) --> edge{{Edge}}
    edge -->|cached| client
    edge -->|miss| api[API]
    subgraph Back end
        api --> auth{Signed in?}
        auth -->|yes| db[(Database)]
        auth -.->|no| deny[/401/]
    end
    db --> api";

/// The newest `count` commits of a made-up branch, as they wait to be pushed.
fn commits(count: usize) -> Vec<Commit> {
    let made = [
        ("Keep an escaped quote inside its string", 2, 12, 3),
        ("Test the tokenizer on escapes, a backslash at the end of the input and the quotes an escape hides", 1, 38, 0),
        ("Drop the notes the parser outgrew", 1, 0, 21),
        ("Merge branch 'main' into fix/escaped-quotes", 0, 0, 0),
        ("Name the spans after what they hold", 6, 84, 61),
        ("Update the lock file", 1, 6, 6),
        ("", 1, 1, 1),
    ];
    let now = unix_now();
    let commit = |(index, (subject, files, added, removed)): (usize, (&str, u32, u32, u32))| Commit {
        hash: format!("{:07x}{}", 0x9b0_4e17 + index * 0x31_7f3d, "c0ffee".repeat(6)).chars().take(40).collect(),
        subject: subject.into(),
        author: "Jerry".into(),
        at: now - 1_700 * (index as u64 * index as u64 + 1),
        files,
        added,
        removed,
    };
    made.into_iter().enumerate().take(count).map(commit).collect()
}

/// A repository mid-change.
pub(super) fn repository() -> GitStatus {
    let file = |path: &str, change, added, removed| GitFile { path: path.into(), change, added, removed };
    GitStatus {
        branch: "fix/escaped-quotes".into(),
        upstream: "origin/fix/escaped-quotes".into(),
        ahead: 2,
        behind: 0,
        files: vec![
            file("src/tokenizer.rs", Change::Modified, 12, 3),
            file("src/parser/expr.rs", Change::Modified, 4, 4),
            file("tests/escapes.rs", Change::Added, 38, 0),
            file("docs/old-notes.md", Change::Deleted, 0, 21),
            file("Cargo.lock", Change::Modified, 6, 6),
        ],
        branches: vec!["main".into(), "fix/escaped-quotes".into(), "feature/spans".into()],
        unpushed: commits(2),
        pushed: commits(5).split_off(2),
        remote: true,
        heard: unix_now() - 240,
        web: Web::of("https://github.com/me/parser.git"),
        ..GitStatus::default()
    }
}

/// A year of made-up usage by two agents: busy days, quiet days and empty ones.
fn ledger(agents: [&str; 2]) -> Ledger {
    let today = day_of(unix_now());
    let mut records = Vec::new();
    for back in 0..380u64 {
        // A fixed scramble of the day, so every run draws the same year.
        let seed = (back * 2_654_435_761) % 97;
        if seed % 5 == 0 || (back > 200 && seed % 2 == 0) {
            continue;
        }
        for turn in 0..=(seed % 4) {
            let models = ["claude-opus-5-5", "claude-sonnet-5-5", "claude-fable-5-2", "openai/gpt-5"];
            let input = 20_000 + seed * 3_100 * (turn + 1);
            let tools = [("Read", false), ("Bash", seed % 7 == 0), ("Edit", false), ("Grep", false)];
            records.push(Record {
                provider: if (seed + turn) % 4 == 3 { "or" } else { "claude-agent" }.into(),
                provider_name: String::new(),
                provider_mark: String::new(),
                day: today - back,
                agent: agents[usize::from((seed + turn) % 3 == 0)].into(),
                session: format!("s{}", back / 3 + turn),
                model: models[((seed + turn) % 4) as usize].into(),
                input,
                output: 900 + seed * 40,
                cached: input * 8 / 10,
                written: input / 20,
                cost: input as f64 * 2.5e-6,
                prompts: u64::from(turn == 0),
                tools: tools
                    .iter()
                    .take((seed % 5) as usize)
                    .map(|(name, failed)| ((*name).to_owned(), *failed))
                    .collect(),
                part: false,
            });
        }
    }
    // Accounts since removed: one recorded before marks were kept, known by its models, and one with its mark.
    for (provider, name, mark, model, input) in [
        ("gone-sales", "Sales", "", "claude-opus-5-5", 2_400_000),
        ("gone-codex", "Office Codex", "codex", "gpt-5.5-codex", 900_000),
    ] {
        records.push(Record {
            provider: provider.into(),
            provider_name: name.into(),
            provider_mark: mark.into(),
            day: today - 3,
            agent: agents[0].into(),
            session: "gone".into(),
            model: model.into(),
            input,
            output: input / 40,
            cached: input * 9 / 10,
            cost: input as f64 * 2.5e-6,
            tools: vec![("Bash".into(), false)],
            ..Record::default()
        });
    }
    Ledger { records }
}

/// Takes out of a scene what counts the time since it was built: a turn at work says no seconds, which
/// would be however long the scenes before it took to draw.
fn settle(shell: &mut Shell) {
    for thread in shell.threads.values_mut() {
        thread.started = None;
    }
}

/// A scene is drawn a while after it was built, longer the more scenes come before it: it reads the same
/// then.
#[test]
fn a_scene_reads_the_same_a_while_after_it_was_built() {
    for later in [0, 1, 20] {
        let starts_over = (super::until(later, STARTS_OVER.0), super::until(later, STARTS_OVER.1));
        assert_eq!(starts_over, ("in 3h 12m".to_owned(), "in 2d 4h".to_owned()), "{later} seconds later");
    }
    // A turn that has written nothing yet: what it draws, started `ago` seconds before.
    let fonts = Fonts::load();
    let quads = |ago: u64| {
        let mut shell = shell();
        shell.send("Make the tokenizer test pass", false, Vec::new(), &mut Vec::new());
        if let Some(thread) = shell.thread_mut() {
            thread.started = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(ago));
        }
        settle(&mut shell);
        let (mut atlas, mut images) = (GlyphAtlas::default(), ImageAtlas::default());
        let mut ui = Ui::default();
        (ui.focused, ui.mouse) = (true, (-1.0, -1.0));
        let view = Rect::new(0.0, 0.0, SIZE.0 as f32, SIZE.1 as f32);
        let mut instances = Vec::new();
        for second in 0..5u8 {
            ui.begin(1.0, 10.0 + f32::from(second));
            let mut p =
                Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, Scheme::Black.palette());
            shell.draw(&mut p, &mut ui, view, Scheme::Black, &mut Vec::new());
            ui.end();
        }
        format!("{instances:?}")
    };
    assert!(quads(0) == quads(5), "a turn says how long it has been at work");
}

/// A session at work with nothing else moving leaves its frames to the app's gentler rate for what
/// shows it works, rather than asking for every refresh of the screen.
#[test]
fn a_busy_session_alone_does_not_ask_for_every_frame() {
    let fonts = Fonts::load();
    let (mut atlas, mut images) = (GlyphAtlas::default(), ImageAtlas::default());
    let mut shell = shell();
    if let Some(thread) = shell.thread_mut() {
        thread.busy = true;
    }
    let mut ui = Ui::default();
    (ui.focused, ui.mouse) = (true, (-1.0, -1.0));
    let view = Rect::new(0.0, 0.0, SIZE.0 as f32, SIZE.1 as f32);
    let palette = Scheme::Black.palette();
    let mut instances = Vec::new();
    for second in 0..5u8 {
        // Long frames, so every ease lands.
        ui.begin(1.0, 10.0 + f32::from(second));
        let mut p = Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, palette);
        shell.draw(&mut p, &mut ui, view, Scheme::Black, &mut Vec::new());
        ui.end();
    }
    assert!(shell.is_busy(), "the session works");
    assert!(!ui.animating, "nothing but what shows it works moves");
}

/// Draws a screen with `draw`, the mouse resting at `mouse`, until its
/// animations settled (and a tooltip there showed), then renders the last frame.
fn frame(
    gpu: &mut Offscreen,
    fonts: &Fonts,
    scheme: Scheme,
    mouse: (f32, f32),
    draw: &mut dyn FnMut(&mut Painter, &mut Ui, Rect),
) -> Vec<u8> {
    let (mut atlas, mut images) = (GlyphAtlas::default(), ImageAtlas::default());
    let mut ui = Ui::default();
    (ui.focused, ui.mouse) = (true, mouse);
    let view = Rect::new(0.0, 0.0, SIZE.0 as f32, SIZE.1 as f32);
    let palette = scheme.palette();
    let mut instances = Vec::new();
    for second in 0..5u8 {
        // A long frame: every ease lands at once. Whole seconds pass, so the caret blinks alike in each.
        ui.begin(1.0, 10.0 + f32::from(second));
        let mut p = Painter::new(fonts, (&mut atlas, &mut images), &mut instances, scale(), view, palette);
        draw(&mut p, &mut ui, view);
        crate::titlebar::draw(&mut p, &mut ui, view, false);
        ui.end();
        // Pictures are decoded on the spot, where the app has a worker do it.
        for key in images.take_wanted() {
            let pixels = crate::image::thumbnail(&key);
            images.insert(key, pixels);
        }
    }
    gpu.render(pixel_size(), &instances, (&mut atlas.uploads, &mut images.uploads), scale(), palette.panel)
}

/// What Claude Code says of an account signed in as `email`.
fn claude(email: &str, plan: &str) -> ClaudeInfo {
    let model = |value: &str, resolved: &str, description: &str| ClaudeModel {
        value: value.into(),
        resolved: resolved.into(),
        description: description.into(),
        efforts: ["low", "medium", "high", "xhigh", "max"].map(str::to_owned).into(),
        ..ClaudeModel::default()
    };
    let mut info = ClaudeInfo {
        models: vec![
            model("default", "claude-opus-5-5", "Opus 5.5 · Best for everyday, complex tasks"),
            model("opus", "claude-opus-5-5", "Opus 5.5 · Best for everyday, complex tasks"),
            model("fable", "claude-fable-5-2", "Fable 5.2 · Most capable for your hardest and longest-running tasks"),
            model("sonnet", "claude-sonnet-5-5", "Sonnet 5.5 · Efficient for routine tasks"),
            model("haiku", "claude-haiku-5-5", "Haiku 5.5 · Fastest for quick answers"),
        ],
        version: "2.1.322".into(),
        ..ClaudeInfo::default()
    };
    info.account.email = email.into();
    info.account.subscription = plan.into();
    info
}

/// Three agents, the first with a session two turns in: reasoning, tool
/// calls (one open, one failed) and an answer with code.
pub(super) fn shell() -> Shell {
    let scout = Agent {
        tagline: "Finds and fixes bugs in this repository.".into(),
        instructions: "You are a careful engineer. Reproduce a bug before you fix it, and keep changes small.".into(),
        workdir: "C:\\code\\parser".into(),
        effort: "high".into(),
        autonomy: Autonomy::Edits,
        color: std::env::var("ATROXABOT_SNAPSHOT_COLOR").unwrap_or_default(),
        ..Agent::new("Scout")
    };
    let mut press =
        Agent { tagline: "Drafts the weekly newsletter.".into(), connection: "or".into(), ..Agent::new("Newsletter") };
    press.created += 1;
    let mut inbox = Agent { tagline: "Triages what comes in.".into(), ..Agent::new("Inbound") };
    inbox.created += 2;

    let mut session = Session::new(&scout.id);
    session.workdir = "C:\\code\\parser".into();
    session.prompt("The tokenizer test fails on escaped quotes. Can you find out why and fix it?", "");
    let call = |id: &str, name: &str, input: &str| {
        AgentEvent::ToolCall(ToolUse { id: id.into(), name: name.into(), input: input.into(), ..ToolUse::default() })
    };
    let result = |id: &str, output: &str, is_error: bool| AgentEvent::ToolResult {
        id: id.into(),
        output: output.into(),
        is_error,
    };
    let answer = "Found it. The escape branch skipped the backslash but not the character after it, so `\\\"` still \
                  ended the string.\n\n```rust\n'\\\\' => {\n    // Skip the escaped character too.\n    self.pos += 2;\n    \
                  continue;\n}\n```\n\nThe test passes now, and the other **14 tokenizer tests** still do.";
    let usage = Usage { input_tokens: 48_210, output_tokens: 1_204, cached_tokens: 44_100, cache_write_tokens: 0 };
    let edit = r#"{"file_path":"src/tokenizer.rs","old_string":"self.pos += 1;","new_string":"self.pos += 2;"}"#;
    let events = [
        AgentEvent::ReplyStarted,
        AgentEvent::Thinking("The failure mentions an escaped quote. The escape branch probably ends early.".into()),
        AgentEvent::Text("I'll run the failing test first, then read the tokenizer.".into()),
        call("t1", "Bash", r#"{"command":"cargo test tokenizer::escaped_quotes"}"#),
        result("t1", "test tokenizer::escaped_quotes ... FAILED\n  left: 2\n right: 1\n[exit code 101]", true),
        call("t2", "Read", r#"{"file_path":"src/tokenizer.rs"}"#),
        result("t2", "   41  '\\\\' => { self.pos += 1; }\n   42  '\"' => break,", false),
        call("t3", "Edit", edit),
        result("t3", "Edited src/tokenizer.rs (1 replacement).", false),
        AgentEvent::Text(answer.into()),
        AgentEvent::ReplyEnded {
            raw: Vec::new(),
            wire: atroxabot_core::Wire::default(),
            model: "claude-opus-5-5".into(),
            usage,
            cost: 0.18,
            problem: String::new(),
        },
        AgentEvent::TurnEnded { problem: None },
    ];
    for event in &events {
        session.apply(event);
    }
    let mut earlier = Session::new(&scout.id);
    earlier.prompt("Review the error messages in the CLI", "");
    earlier.updated -= 7_200;
    let mut other = Session::new(&press.id);
    other.prompt("Draft this week's issue from the changelog", "");
    other.apply(&AgentEvent::Text("Here is a first draft of issue 42, in three sections.".into()));
    other.updated -= 3_600;

    let work = Connection {
        id: "work".into(),
        name: "Work".into(),
        config_dir: "/accounts/work".into(),
        ..Connection::claude_agent()
    };
    let router = Connection {
        id: "or".into(),
        kind: ConnectionKind::OpenAi,
        name: "OpenRouter".into(),
        base_url: "https://openrouter.ai/api/v1".into(),
        api_key: Some("sk-or-secret".into()),
        ..Connection::default()
    };
    let codex = Connection { id: "codex".into(), ..Connection::codex("Codex") };
    let antigravity = Connection { id: "agy".into(), ..Connection::antigravity("Antigravity") };
    let grok = Connection { id: "grok".into(), ..Connection::grok("Grok Build") };
    let config = Config {
        connections: vec![work, router, codex, antigravity, grok],
        voice: VoiceSettings { provider: "fish".into(), fish_key: Some("secret".into()), ..VoiceSettings::default() },
        mcp: vec![McpServer {
            name: "files".into(),
            command: "npx -y @modelcontextprotocol/server-filesystem C:\\notes".into(),
            enabled: true,
            ..McpServer::default()
        }],
        recent_folders: vec!["C:\\code\\parser".into(), "C:\\code\\website".into(), "C:\\Users\\me\\notes".into()],
        ..Config::default()
    };
    let summaries = vec![session.summary(), other.summary(), earlier.summary()];
    let mut shell = Shell::new(config, vec![scout, press, inbox], summaries);
    shell.cores = 8;
    shell.claude_info(Connection::CLAUDE_AGENT, Ok(claude("me@example.com", "Claude Max")));
    shell.claude_info("work", Ok(claude("", "")));
    let model = |id: &str, name: &str, description: &str, is_default| CodexModel {
        id: id.into(),
        name: name.into(),
        description: description.into(),
        efforts: ["low", "medium", "high", "xhigh"].map(str::to_owned).into(),
        default_effort: "medium".into(),
        is_default,
        hidden: false,
    };
    let codex = CodexInfo {
        version: "0.167.1".into(),
        account: Some(CodexAccount { kind: "chatgpt".into(), email: "me@example.com".into(), plan: "plus".into() }),
        models: vec![
            model("gpt-6-astra", "GPT-6-Astra", "Frontier intelligence for the most demanding work.", false),
            model("gpt-6.1-sol", "GPT-6.1-Sol", "Latest workhorse model for coding and everyday work.", true),
        ],
        ..CodexInfo::default()
    };
    shell.codex_info("codex", Ok(codex), &mut Vec::new());
    let level = |id: &str| AcpEffort { id: id.into(), name: id.into() };
    let levels = || vec![level("low"), level("medium"), level("high")];
    let model = |id: &str, name: &str| AcpModel { id: id.into(), name: name.into(), description: String::new() };
    let antigravity = AcpInfo {
        version: "1.5.12".into(),
        signed_in: true,
        catalog: AcpCatalog {
            models: vec![model("gemini-3-pro", "Gemini 3 Pro"), model("gemini-3-flash", "Gemini 3 Flash")],
            model: "gemini-3-pro".into(),
            efforts: levels(),
            effort: "high".into(),
        },
        efforts: vec![("gemini-3-pro".into(), levels()), ("gemini-3-flash".into(), levels())],
        commands: Vec::new(),
    };
    shell.acp_info("agy", Ok(antigravity));
    let grok = AcpInfo {
        version: "2.0.3".into(),
        signed_in: true,
        catalog: AcpCatalog {
            models: vec![model("grok-4.7", "Grok 4.7"), model("composer-2.5", "Composer 2.5")],
            model: "grok-4.7".into(),
            efforts: levels(),
            effort: "medium".into(),
        },
        efforts: vec![("grok-4.7".into(), levels())],
        commands: Vec::new(),
    };
    shell.acp_info("grok", Ok(grok));
    let listed = vec![
        Model { id: "anthropic/claude-opus-5.5".into(), name: "Claude Opus 5.5".into(), ..Model::default() },
        Model { id: "openai/gpt-5".into(), name: "GPT-5".into(), ..Model::default() },
    ];
    shell.models_loaded("or", Ok(listed));
    let id = session.id.clone();
    let mut thread = Thread::new(session);
    thread.open_block(1, 3);
    shell.threads.insert(id.clone(), thread);
    shell.current = Some(id);
    shell
}

/// Writes RGBA `pixels` as a PNG.
pub(crate) fn write_png(path: &Path, (width, height): (u32, u32), pixels: &[u8]) {
    let file = std::io::BufWriter::new(std::fs::File::create(path).expect("snapshot file"));
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("PNG header");
    writer.write_image_data(pixels).expect("PNG data");
}

/// Draws the app's icon (its mark on a dark tile) at every size the
/// platforms want, into the folder `ATROXABOT_ICON` names (the test runs in
/// `crates/desktop`, so a relative path starts there):
/// `ATROXABOT_ICON=assets/icon cargo test -p atroxabot icon -- --ignored`
/// It also draws the logo for use outside the app into `branding/` at the
/// workspace's root: square to its corners, as whoever shows it rounds it.
#[test]
#[ignore = "draws on the GPU; run by hand to make the icon again"]
fn icon() {
    let Some(dir) = std::env::var_os("ATROXABOT_ICON").map(PathBuf::from) else { return };
    let Some(mut gpu) = Offscreen::new() else { return };
    let fonts = Fonts::load();
    let branding = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../branding");
    std::fs::create_dir_all(&branding).expect("branding folder");
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 256, 1024].map(|size| (size, false));
    for (size, square) in sizes.into_iter().chain([(500, true), (2000, true)]) {
        let (mut atlas, mut images) = (GlyphAtlas::default(), ImageAtlas::default());
        let side = size as f32;
        let view = Rect::new(0.0, 0.0, side, side);
        let mut instances = Vec::new();
        let palette = Scheme::Black.palette();
        let mut p = Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, palette);
        // macOS wants air around the tile; the others fill the square.
        let inset = if size == 1024 { side * 0.1 } else { 0.0 };
        let tile = Rect::new(inset, inset, side - 2.0 * inset, side - 2.0 * inset);
        // The square one keeps its mark clear of a round crop.
        let (radius, mark) = if square { (0.0, tile.w * 0.85) } else { (tile.w * 0.225, tile.w) };
        p.gradient(tile, crate::paint::hex(0x242428), crate::paint::hex(0x0C0C0E), radius);
        p.logo(crate::logo::Logo::App, (side * 0.5, side * 0.5), mark, crate::paint::hex(0xF2EEE6));
        let pixels = gpu.render((size, size), &instances, (&mut atlas.uploads, &mut images.uploads), 1.0, [0.0; 4]);
        let path = match size {
            _ if square => branding.join(format!("atroxabot-{size}.png")),
            1024 => dir.join("macos.png"),
            _ => dir.join(format!("{size}.png")),
        };
        write_png(&path, (size, size), &pixels);
    }
}
