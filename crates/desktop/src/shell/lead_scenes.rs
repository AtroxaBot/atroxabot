//! The scenes of an agent's lead for `snapshot.rs`: made by what the lead's tools really answer and what
//! its sessions really say, so that a scene shows what the app would.

#[cfg(windows)]
use atroxabot_core::Agent;
use atroxabot_core::{AgentEvent, Ask, Block, Entry, Lead, Sender, ToolUse, Verdict};
use serde_json::{Value, json};

use super::Shell;
use super::menu::Menu;
use super::snapshot::shell;
use crate::app::Action;
use crate::paint::Rect;

/// A lead's conversation as it is played.
struct Played {
    shell: Shell,
    lead: String,
    calls: usize,
}

impl Played {
    /// The lead of the example's agent, told what the user wants.
    fn new() -> Self {
        let mut shell = shell();
        // Where the sessions work is there, as the app looks.
        for project in ["website", "parser"] {
            let folder = project_folder(project);
            let _ = std::fs::create_dir_all(&folder);
            shell.config.use_folder(&folder);
        }
        shell.open_lead(&mut Vec::new());
        let words = "Escapes are fixed in the tokenizer. Now bring the docs and the CLI's error messages in line with it, \
                     and have somebody look at why the parser got slower.";
        shell.send(words, false, Vec::new(), &mut Vec::new());
        let lead = shell.current.clone().unwrap_or_default();
        Self { shell, lead, calls: 0 }
    }

    fn says(&mut self, session: &str, words: &str) -> &mut Self {
        self.shell.agent_event(session, AgentEvent::Text(words.into()), &mut Vec::new());
        self
    }

    fn ends(&mut self, session: &str) -> &mut Self {
        self.shell.agent_event(session, AgentEvent::TurnEnded { problem: None }, &mut Vec::new());
        self
    }

    /// `session` uses a tool; without an `output` it is still at it.
    fn uses(&mut self, session: &str, name: &str, input: &Value, output: Option<&str>) -> &mut Self {
        self.calls += 1;
        let id = format!("c{}", self.calls);
        let call = ToolUse { id: id.clone(), name: name.into(), input: input.to_string(), ..ToolUse::default() };
        self.shell.agent_event(session, AgentEvent::ToolCall(call), &mut Vec::new());
        if let Some(output) = output {
            let result = AgentEvent::ToolResult { id, output: output.into(), is_error: false };
            self.shell.agent_event(session, result, &mut Vec::new());
        }
        self
    }

    /// The lead calls one of its tools and reads what the app answers, which is returned.
    fn calls(&mut self, name: &str, input: &Value) -> String {
        let lead = self.lead.clone();
        let (tool, id) = (format!("mcp__atroxabot__{name}"), format!("h{}", self.calls));
        self.calls += 1;
        let call = ToolUse { id: id.clone(), name: tool.clone(), input: input.to_string(), ..ToolUse::default() };
        self.shell.agent_event(&lead, AgentEvent::ToolCall(call), &mut Vec::new());
        let mut actions = Vec::new();
        let asked = AgentEvent::Host { id: id.clone(), name: tool, input: input.to_string() };
        self.shell.agent_event(&lead, asked, &mut actions);
        let answer = actions.into_iter().find_map(|action| match action {
            Action::Decide { ask, verdict: Verdict::Answer(said), .. } if ask == id => Some((said, false)),
            Action::Decide { ask, verdict: Verdict::Refuse(why), .. } if ask == id => Some((why, true)),
            _ => None,
        });
        // What is read off the UI thread answers in words nobody sees here.
        let (output, is_error) = answer.unwrap_or_default();
        self.shell.agent_event(&lead, AgentEvent::ToolResult { id, output: output.clone(), is_error }, &mut Vec::new());
        output
    }

    /// The lead starts a session: its id.
    fn starts(&mut self, title: &str, brief: &str, project: &str) -> String {
        self.starts_on(title, brief, project, ("", ""))
    }

    /// The same, on a model and at an effort the user named.
    fn starts_on(&mut self, title: &str, brief: &str, project: &str, (model, effort): (&str, &str)) -> String {
        let input = json!({
            "title": title, "brief": brief, "folder": project_folder(project), "model": model, "effort": effort,
        });
        let said = self.calls("start_session", &input);
        said.lines().find_map(|line| line.strip_prefix("id: ")).unwrap_or_default().to_owned()
    }

    fn reads(&mut self) -> &mut Self {
        let lead = self.lead.clone();
        self.says(&lead, "I'll look at what is there already.");
        self.calls("list_sessions", &json!({}));
        self
    }

    /// The user said it may start sessions without asking.
    fn free(&mut self) {
        if let Some(thread) = self.shell.threads.get_mut(&self.lead) {
            thread.session.lead = Some(Lead { free: true });
        }
    }

    /// It started three, which are at work on their own things.
    fn team(&mut self) -> [String; 3] {
        let lead = self.lead.clone();
        self.reads();
        self.free();
        self.says(&lead, "The tokenizer work is done and nobody is on the rest, so I'll split it in three.");
        let new = BRIEFS.map(|(title, brief, project)| {
            let on = if title.starts_with("Why") { ("gpt-6.1-sol", "high") } else { ("", "") };
            self.starts_on(title, brief, project, on)
        });
        self.says(&lead, "All three are at work. I'll check each one's changes when it is done.");
        self.uses(&new[0], "Edit", &json!({ "file_path": "docs/escapes.md" }), None);
        self.uses(
            &new[1],
            "Bash",
            &json!({ "command": "cargo test -p cli", "description": "Run the CLI's tests" }),
            None,
        );
        self.uses(&new[2], "Grep", &json!({ "pattern": "fn parse_" }), None);
        new
    }

    /// The same, told of one that is done and one that asks, with a request left to the user.
    fn later(&mut self) -> [String; 3] {
        let (lead, new) = (self.lead.clone(), self.team());
        self.ends(&lead);
        self.says(&new[0], "The page on escapes now says what the tokenizer does. `mdbook test` passes.").ends(&new[0]);
        self.calls("read_session", &json!({ "session": new[0] }));
        self.uses(
            &lead,
            "Bash",
            &json!({ "command": "git diff main", "description": "Read the changes of the docs" }),
            Some("ok"),
        );
        let link = atroxabot_core::lead::link("Docs on escapes", &new[0]);
        self.says(&lead, &format!("{link} is done and right: I read the change, and its examples run."));
        self.calls(
            "message_session",
            &json!({ "session": new[1], "text": "Name the column too, as the docs do now." }),
        );
        new
    }
}

/// What the example's three sessions are started on.
const BRIEFS: [(&str, &str, &str); 3] = [
    (
        "Docs on escapes",
        "Bring docs/escapes.md in line with the tokenizer: an escaped quote stays inside its string.",
        "website",
    ),
    (
        "CLI error messages",
        "Go through the messages the CLI prints for a bad escape, and make each say where it is.",
        "parser",
    ),
    (
        "Why the parser got slower",
        "Find out since which commit the parser is slower. Change nothing: report it.",
        "parser",
    ),
];

/// The folder of the example's `project`.
fn project_folder(project: &str) -> String {
    std::env::temp_dir().join("atroxabot-scenes").join(project).display().to_string()
}

/// What goes on for a while.
const LONG: &str = "What is known: the escape branch of `src/tokenizer.rs` now skips the character after a backslash, \
    so an escaped quote no longer ends the string. The docs still say it does, in two places.\n\nWhere to look: \
    `docs/escapes.md`, and the example in `docs/strings.md`.\n\nLeave the tokenizer itself alone.\n\nHow to check: \
    `mdbook test docs` runs the examples.\n\nReport what you changed in two lines.";

/// A user who is played, for a lead at work for real (`app/lead_live.rs`).
#[cfg(windows)]
impl Shell {
    /// The only agent there is becomes `agent`.
    pub(crate) fn live_agent(&mut self, agent: Agent) {
        self.agent = Some(agent.id.clone());
        self.agents = vec![agent];
    }

    /// The user writes `words` in a new session of their own in `folder`.
    pub(crate) fn live_first(&mut self, folder: &str, words: &str, actions: &mut Vec<Action>) {
        self.new_session();
        self.set_folder(folder, actions);
        self.send(words, false, Vec::new(), actions);
    }

    /// The user, who works in `folder`, writes `words` to the lead.
    pub(crate) fn live_begin(&mut self, folder: &str, words: &str, actions: &mut Vec<Action>) {
        self.config.use_folder(folder);
        self.open_lead(actions);
        self.send(words, false, Vec::new(), actions);
    }

    /// Says yes to what the lead's page asks, and picks the last answer of a question. Returns what it was.
    pub(crate) fn live_step(&mut self, actions: &mut Vec<Action>) -> Option<String> {
        match self.facing()? {
            super::lead::Facing::Start(new) => {
                let told: Vec<String> = new
                    .iter()
                    .map(|one| {
                        let brief = one.led.as_ref().map(|led| led.waiting.as_str()).unwrap_or_default();
                        format!(
                            "\n  {} (worktree: {})\n    {}",
                            one.title,
                            one.worktree.is_some(),
                            brief.replace('\n', "\n    ")
                        )
                    })
                    .collect();
                self.answer_lead(true, false, actions);
                Some(format!("asks to start:{} -> yes", told.concat()))
            }
            super::lead::Facing::Access(asked) => {
                self.answer_lead(true, false, actions);
                Some(format!("asks for {asked:?} -> yes"))
            }
            super::lead::Facing::Ask { ask, passed, .. } => {
                let of = passed.map_or("the lead itself".to_owned(), |(title, said)| format!("{title} (\"{said}\")"));
                let questions = atroxabot_core::lead::questions(&ask);
                let answers: Vec<String> =
                    questions.iter().map(|(_, options)| options.last().cloned().unwrap_or_default()).collect();
                let verdict = atroxabot_core::lead::answered(&ask, &answers).map_or(Verdict::Allow, Verdict::Answer);
                let told = format!("{of} asks: {} {} {questions:?} -> {verdict:?}", ask.tool, ask.summary);
                self.decide(verdict, actions);
                Some(told)
            }
        }
    }

    /// Whether something goes on, or will by itself.
    pub(crate) fn live_works(&self) -> bool {
        self.threads.values().any(|thread| thread.busy || thread.desk.waits() || thread.at_work())
            || self.sessions.iter().any(|known| known.led.as_ref().is_some_and(|led| !led.waiting.is_empty()))
    }

    /// What was said and done, session by session.
    pub(crate) fn live_report(&self) -> String {
        let mut out = String::new();
        for thread in self.threads.values() {
            let hold = atroxabot_core::lead::Hold::User;
            let own = &thread.session;
            out += "\n\n==========\n(thinks with ";
            out += &[own.provider.as_str(), &own.model, &own.effort].join(" ");
            out += ")\n";
            out += &atroxabot_core::lead::page(&thread.session, thread.trouble(), hold, None);
        }
        out + &format!("\n\nnotices: {:?}", self.notices)
    }
}

/// Every scene, by its name, and where the mouse rests in it.
pub(super) fn scenes() -> Vec<(&'static str, Shell, (f32, f32))> {
    let begun = |play: &dyn Fn(&mut Played)| {
        let mut played = Played::new();
        play(&mut played);
        played.shell
    };
    let command = |id: &str| Ask {
        id: id.into(),
        tool: "Bash".into(),
        summary: "git push origin docs-on-escapes".into(),
        always: true,
        ..Ask::default()
    };
    let question = Ask {
        id: "q".into(),
        tool: super::question::TOOL.into(),
        input:
            json!({ "questions": [{ "question": "Which of the two should the message name first?", "header": "Order",
            "options": [{ "label": "The file and line", "description": "As rustc does it" },
                { "label": "What is wrong", "description": "As the CLI does it now" }] }] })
            .to_string(),
        ..Ask::default()
    };
    let leaves = |played: &mut Played, session: &str, ask: &Ask, why: &str| {
        played.shell.agent_event(session, AgentEvent::Permission(ask.clone()), &mut Vec::new());
        let settle = json!({ "session": session, "request": ask.id, "decision": "user", "reason": why });
        played.calls("settle_request", &settle);
        let lead = played.lead.clone();
        played.ends(&lead);
    };
    let first = |shell: &Shell| shell.sessions.iter().find(|known| known.led.is_some()).map(|known| known.id.clone());
    let still = vec![
        ("lead-welcome", {
            let mut welcome = shell();
            welcome.open_lead(&mut Vec::new());
            welcome
        }),
        (
            "lead-starts",
            begun(&|played| {
                played.reads();
                for (title, brief, project) in BRIEFS {
                    played.starts(title, brief, project);
                }
                let lead = played.lead.clone();
                played.says(&lead, "These three do not touch the same files. Say yes and they start.").ends(&lead);
            }),
        ),
        (
            "lead-team",
            begun(&|played| {
                played.team();
            }),
        ),
        (
            "lead-news",
            begun(&|played| {
                played.later();
            }),
        ),
        (
            "lead-access",
            begun(&|played| {
                let theirs = played.shell.sessions.iter().find(|known| known.title.starts_with("Review the error"));
                let theirs = theirs.map(|known| known.id.clone()).unwrap_or_default();
                played.reads();
                let why = "It already went through half of the error messages: I'd have it finish them rather than start over.";
                played.calls("request_access", &json!({ "session": theirs, "why": why }));
                let lead = played.lead.clone();
                played.ends(&lead);
            }),
        ),
        // The user says how: which project, which model, which level; and has one that runs changed.
        (
            "lead-models",
            begun(&|played| {
                let lead = played.lead.clone();
                played.free();
                let first = played.starts_on(BRIEFS[1].0, BRIEFS[1].1, BRIEFS[1].2, ("sonnet", "low"));
                played.says(&lead, "It is at work on Sonnet at low, as you asked.").ends(&lead);
                played.uses(
                    &first,
                    "Bash",
                    &json!({ "command": "cargo test -p cli", "description": "Run the CLI's tests" }),
                    None,
                );
                let words = "Put @\"CLI error messages\" on Opus, extra high. And one for the docs, with Codex.";
                played.shell.send(words, false, Vec::new(), &mut Vec::new());
                played.calls("list_models", &json!({}));
                played.calls("set_model", &json!({ "session": first, "model": "opus", "effort": "extra high" }));
                played.starts_on(BRIEFS[0].0, BRIEFS[0].1, BRIEFS[0].2, ("GPT-6.1-Sol", ""));
                played
                    .says(&lead, "Both are set. The one on the CLI goes on with Opus after the turn it is in.")
                    .ends(&lead);
            }),
        ),
        (
            "lead-access-more",
            begun(&|played| {
                let theirs: Vec<String> = (played.shell.sessions.iter())
                    .filter(|known| !known.lead && known.agent == played.shell.sessions[0].agent)
                    .map(|known| known.id.clone())
                    .collect();
                played.reads();
                for (id, why) in
                    theirs.iter().zip(["To have the slow test looked at", "To finish the messages it began"])
                {
                    played.calls("request_access", &json!({ "session": id, "why": why }));
                }
                let lead = played.lead.clone();
                played.ends(&lead);
            }),
        ),
        (
            "lead-approval",
            begun(&|played| {
                let new = played.team();
                leaves(
                    played,
                    &new[0],
                    &command("a"),
                    "The docs are done and checked. This puts the branch on GitHub.",
                );
            }),
        ),
        (
            "lead-question",
            begun(&|played| {
                let new = played.team();
                leaves(played, &new[1], &question, "The docs say nothing about this, and both are used today.");
            }),
        ),
        (
            "lead-stopped",
            begun(&|played| {
                let new = played.team();
                let lead = played.lead.clone();
                played.shell.stop(&mut Vec::new());
                played.ends(&lead).ends(&new[0]);
            }),
        ),
        ("lead-session", {
            let mut shell = begun(&|played| {
                played.team();
            });
            if let Some(worker) = first(&shell) {
                shell.open_session(&worker, &mut Vec::new());
            }
            shell
        }),
        // What the lead wrote waits for its next step.
        ("lead-session-told", {
            let mut played = Played::new();
            let new = played.team();
            let words = "Name the file in the message too, as `check` does.";
            played.shell.follow_up_by(&new[1], Sender::Lead, words, Vec::new(), &mut Vec::new());
            played.shell.open_session(&new[1], &mut Vec::new());
            played.shell
        }),
        ("lead-session-held", {
            let mut played = Played::new();
            let new = played.team();
            played.says(&new[1], "Every message now names the file, the line and the column.").ends(&new[1]);
            played.shell.open_session(&new[1], &mut Vec::new());
            played.shell.send("Leave the messages of `check` as they are", false, Vec::new(), &mut Vec::new());
            played.says(&new[1], "Understood: `check` stays as it is.").ends(&new[1]);
            played.shell
        }),
        ("lead-session-waits", {
            let mut played = Played::new();
            played.shell.config.lead_at_once = Some(2);
            played.free();
            let new = BRIEFS.map(|(title, brief, project)| played.starts(title, brief, project));
            played.shell.open_session(&new[2], &mut Vec::new());
            played.shell
        }),
        ("lead-session-long", {
            let mut played = Played::new();
            played.free();
            let brief = format!("## The goal\n{}\n\n{}", BRIEFS[0].1, LONG);
            let new = played.starts(BRIEFS[0].0, &brief, BRIEFS[0].2);
            played.shell.open_session(&new, &mut Vec::new());
            played.shell
        }),
        // All that a lead does, one after the other, with what it looked at opened.
        ("lead-all", {
            let mut played = Played::new();
            let new = played.later();
            let lead = played.lead.clone();
            played.calls("stop_session", &json!({ "session": new[2] }));
            played.ends(&new[2]);
            // What the lead wrote it meanwhile is read as a turn of its own.
            played.says(&new[1], "Every message names the line.").ends(&new[1]);
            played.says(&new[1], "And the column.").ends(&new[1]).ends(&lead);
            played.calls("read_session", &json!({ "session": new[1] }));
            for (command, about) in
                [("git diff main --stat", "See what changed"), ("cargo test -p cli", "Run the tests")]
            {
                played.uses(&lead, "Bash", &json!({ "command": command, "description": about }), Some("ok"));
            }
            played.says(&lead, "Both are right.");
            played.calls("release_session", &json!({ "session": new[1] }));
            played.shell.delete_session(&new[2], false, &mut Vec::new());
            played.says(&lead, "The rest is yours to look at.").ends(&lead);
            if let Some(thread) = played.shell.threads.get_mut(&lead) {
                let last = thread.session.entries.len() - 1;
                thread.open.insert((last, 0));
            }
            played.shell
        }),
        ("lead-mention", {
            let mut played = Played::new();
            played.later();
            played.shell.composer.editor.insert("How far is @cli");
            played.shell
        }),
        ("lead-panel", {
            let mut played = Played::new();
            played.later();
            played.shell.config.panel = true;
            played.shell
        }),
        ("menu-lead-at-once", {
            let mut shell = shell();
            shell.open_menu(Menu::LeadAtOnce, Rect::new(900.0, 500.0, 120.0, 30.0));
            shell
        }),
    ];
    still.into_iter().map(|(name, shell)| (name, shell, (-1.0, -1.0))).collect()
}

#[test]
fn each_thing_a_lead_did_shows_in_one_way() {
    use super::lead_page::{Shown, Told};
    let (_, mut shell, _) = scenes().into_iter().find(|(name, ..)| *name == "lead-all").expect("the scene");
    let lead = shell.current.clone().expect("the lead");
    let thread = shell.threads.get_mut(&lead).expect("its conversation");
    let entries = thread.session.entries.clone();
    let mut ways = Vec::new();
    for (base, entry) in entries.iter().enumerate() {
        let Entry::Reply(reply) = entry else { continue };
        let told = Told { base, before: &entries[..base], blocks: &reply.blocks, live: false };
        for (at, block) in reply.blocks.iter().enumerate() {
            let Block::Tool(call) = block else { continue };
            let name = call.name.rsplit("__").next().unwrap_or_default().to_owned();
            ways.push((name, thread.shows_as(told, at).expect("a call")));
        }
    }
    assert_eq!(ways.iter().filter(|(_, shown)| *shown == Shown::Board).count(), 3, "a row for each it started");
    for (name, shown) in ways {
        let way = match name.as_str() {
            "start_session" => Shown::Board,
            "list_sessions" | "read_session" | "Bash" => Shown::Look,
            _ => Shown::Line,
        };
        assert_eq!(shown, way, "{name}");
    }
}

#[test]
fn every_scene_is_what_it_says() {
    let scenes = scenes();
    let named = |name: &str| &scenes.iter().find(|(known, ..)| *known == name).expect(name).1;
    let asks = |name: &str| format!("{:?}", named(name).facing().expect(name));
    assert!(asks("lead-starts").starts_with("Start("));
    assert!(asks("lead-access").starts_with("Access"));
    assert!(matches!(named("lead-access-more").facing(), Some(super::lead::Facing::Access(asked)) if asked.len() == 2));
    assert!(asks("lead-approval").contains("puts the branch"));
    assert!(asks("lead-question").contains("both are used"));
    let calls = |shell: &Shell| {
        let thread = shell.thread().expect("a conversation");
        let blocks = thread.session.entries.iter().filter_map(|entry| match entry {
            Entry::Reply(reply) => Some(reply.blocks.iter()),
            _ => None,
        });
        let failed = blocks.flatten().filter_map(|block| match block {
            Block::Tool(call) if call.is_error => Some(format!("{}: {:?}", call.name, call.output)),
            _ => None,
        });
        failed.collect::<Vec<_>>()
    };
    for (name, shell, _) in scenes.iter().filter(|(_, shell, _)| shell.thread().is_some()) {
        // The example's own first command fails; no call of the lead's does.
        let failed = calls(shell);
        assert_eq!(failed.len(), usize::from(*name == "menu-lead-at-once"), "{name}: {failed:?}");
    }
    assert!(named("lead-welcome").on_lead());
}
