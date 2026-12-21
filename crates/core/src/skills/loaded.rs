//! Which skills a conversation pulled in. A skill is loaded when its
//! instructions enter the context, and every engine does that its own way:
//!
//! - Claude Code calls its `Skill` tool, or the user starts a message with
//!   the skill's name (`/pdf`), which it expands itself with no tool call;
//!   such a message is told from any other by the skills Claude Code says
//!   it lists to the model ([`ContextPart::SKILLS`]).
//! - An agent on an API calls the app's own [`TOOL`].
//! - Codex, Antigravity and Grok read the skill's `SKILL.md`, as a file or
//!   with a command.
//!
//! What a subagent loads is in its own context, not the conversation's,
//! and what was loaded before an API engine's summary went with the
//! messages it replaced. Claude Code keeps the skills it was asked for
//! across its own summaries.

use serde_json::Value;

use super::{PLUGIN, TOOL};
use crate::session::{Block, ContextPart, Entry, Session, ToolUse};

/// Most skills a conversation is said to hold: far more than one loads.
const MOST: usize = 64;
/// Longest name kept, in characters (the Agent Skills limit, and a plugin's name before it).
const LONGEST: usize = 128;
/// The file that makes a folder a skill.
const FILE: &str = "SKILL.md";

/// A skill whose instructions the conversation holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Loaded {
    /// Its name, as the engine knows it (`pdf`, `plugin:name`).
    pub name: String,
    /// Whether the user asked for it (a message that starts with its name), rather than the agent on its own.
    pub asked: bool,
    /// How many of the user's messages came since it was last loaded: 0 for one of the turn at hand.
    pub turns: u32,
    /// How many times it was loaded.
    pub times: u32,
}

/// The names of the skills the session's engine lists to the model, where it said them.
pub fn listed(session: &Session) -> impl Iterator<Item = &str> {
    let part = session.context.iter().find(|part| part.name == ContextPart::SKILLS);
    part.into_iter().flat_map(|part| &part.parts).map(|skill| skill.name.as_str())
}

/// The skills `session` holds, the one loaded last first.
#[must_use]
pub fn loaded(session: &Session) -> Vec<Loaded> {
    // Each with the turn it was last loaded in.
    let mut held: Vec<(Loaded, u32)> = Vec::new();
    let mut turn = 0_u32;
    // The skill the turn's message starts with, if it names one.
    let mut asked: Option<&str> = None;
    for entry in &session.entries {
        match entry {
            Entry::User { text, .. } => {
                turn += 1;
                asked = slash(text);
                // One the engine lists is expanded by the engine itself, with no call to show for it.
                let known = asked.and_then(|name| listed(session).find(|skill| same_name(skill, name)));
                if let Some(name) = known {
                    hold(&mut held, name, true, turn);
                }
            }
            // An API engine's requests start here: what was loaded before is no longer sent.
            Entry::Summary { .. } => held.clear(),
            Entry::Note { .. } => {}
            Entry::Reply(reply) => {
                let calls = reply.blocks.iter().filter_map(|block| match block {
                    Block::Tool(call) if !call.is_error && !call.denied => Some(call),
                    _ => None,
                });
                for call in calls {
                    for name in named(call) {
                        let wanted = asked.is_some_and(|asked| same_name(asked, &name));
                        hold(&mut held, &name, wanted, turn);
                    }
                }
            }
        }
    }
    held.into_iter().rev().map(|(skill, at)| Loaded { turns: turn - at, ..skill }).collect()
}

/// Notes that `name` was loaded in `turn`: once more, if it was held already.
fn hold(held: &mut Vec<(Loaded, u32)>, name: &str, asked: bool, turn: u32) {
    let name: String = name.chars().take(LONGEST).collect();
    let (mut skill, _) = match held.iter().position(|(skill, _)| same_name(&skill.name, &name)) {
        Some(at) => held.remove(at),
        None => (Loaded::default(), 0),
    };
    // The fuller name says more: `plugin:name` rather than the folder it was read from.
    if name.len() > skill.name.len() {
        skill.name = name;
    }
    skill.asked |= asked;
    skill.times += 1;
    held.push((skill, turn));
    if held.len() > MOST {
        held.remove(0);
    }
}

/// The name a message starts with, when it starts with a slash.
fn slash(text: &str) -> Option<&str> {
    text.trim_start().strip_prefix('/')?.split_whitespace().next()
}

/// A skill's name without the plugin it is of: `cleanup` of `fstack-extras:cleanup`.
#[must_use]
pub fn short_name(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, short)| short)
}

/// Whether two names are of one skill: the same, or one the other without the plugin it is of.
#[must_use]
pub fn same_name(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || short_name(a).eq_ignore_ascii_case(b) || a.eq_ignore_ascii_case(short_name(b))
}

/// The skills the tool call `call` loads: mostly none.
fn named(call: &ToolUse) -> Vec<String> {
    let tool = call.name.as_str();
    let text = |input: &Value, key: &str| input.get(key).and_then(Value::as_str).map(str::trim).map(str::to_owned);
    if tool == "Skill" || tool == TOOL {
        let input = serde_json::from_str::<Value>(&call.input).unwrap_or(Value::Null);
        let name = ["skill", "name", "command"].iter().find_map(|key| text(&input, key)).unwrap_or_default();
        let name = name.trim_start_matches('/');
        let name = name.strip_prefix(PLUGIN).and_then(|rest| rest.strip_prefix(':')).unwrap_or(name);
        return if name.is_empty() { Vec::new() } else { vec![name.to_owned()] };
    }
    let reads = tool.eq_ignore_ascii_case("read");
    let runs = ["bash", "shell"].iter().any(|name| tool.eq_ignore_ascii_case(name));
    // Nearly every read and command is of something else: those are not even parsed.
    if !(reads || runs) || !call.input.contains(FILE) {
        return Vec::new();
    }
    let input = serde_json::from_str::<Value>(&call.input).unwrap_or(Value::Null);
    if reads {
        let path = ["file_path", "path"].iter().find_map(|key| text(&input, key)).unwrap_or_default();
        return of_path(&path).map(str::to_owned).into_iter().collect();
    }
    let command = text(&input, "command").unwrap_or_default();
    let mut names: Vec<String> = Vec::new();
    for word in command.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ';' | '|' | '&' | '(' | ')')) {
        if let Some(name) = of_path(word).filter(|name| !names.iter().any(|known| known == name)) {
            names.push(name.to_owned());
        }
    }
    names
}

/// The skill whose `SKILL.md` `path` is: the folder it is in, when that is a name a skill can have.
fn of_path(path: &str) -> Option<&str> {
    let mut parts = path.rsplit(['/', '\\']);
    if parts.next() != Some(FILE) {
        return None;
    }
    let folder = parts.next()?;
    let plain = folder.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'));
    (plain && !folder.is_empty() && folder.chars().count() <= 64 && folder.chars().any(char::is_alphanumeric))
        .then_some(folder)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::session::Reply;

    fn call(name: &str, input: &Value) -> Block {
        Block::Tool(ToolUse { name: name.into(), input: input.to_string(), ..ToolUse::default() })
    }

    fn reply(blocks: Vec<Block>) -> Entry {
        Entry::from(Reply { blocks, ..Reply::default() })
    }

    fn user(text: &str) -> Entry {
        Entry::User { text: text.into(), note: String::new(), files: Vec::new(), by: crate::Sender::User }
    }

    fn seen(session: &Session) -> Vec<(String, bool, u32, u32)> {
        loaded(session).into_iter().map(|skill| (skill.name, skill.asked, skill.turns, skill.times)).collect()
    }

    #[test]
    fn every_engine_s_way_of_loading_a_skill_is_read() {
        let mut session = Session::new("a");
        session.entries = vec![
            user("Fill in this form"),
            reply(vec![
                call("Skill", &json!({ "skill": "anthropic-skills:pdf", "args": "form.pdf" })),
                call("skill", &json!({ "name": "library:docx" })),
                call("Read", &json!({ "file_path": "/home/u/.atroxabot/library/skills/xlsx/SKILL.md" })),
                call(
                    "Bash",
                    &json!({ "command": "sed -n '1,80p' \"C:\\skills\\pptx\\SKILL.md\" | head; cat a/SKILL.md" }),
                ),
                call("Bash", &json!({ "command": "ls skills/*/SKILL.md; cat SKILL.md notes/SKILL.md.bak" })),
                call("Read", &json!({ "file_path": "src/main.rs" })),
                call("Skill", &json!("junk")),
            ]),
        ];
        let names: Vec<String> = loaded(&session).into_iter().map(|skill| skill.name).collect();
        assert_eq!(names, ["a", "pptx", "xlsx", "docx", "anthropic-skills:pdf"], "the newest first");

        // One that failed, was refused, or is a subagent's own, loaded nothing here.
        let failed =
            ToolUse { name: "Skill".into(), input: r#"{"skill":"x"}"#.into(), is_error: true, ..ToolUse::default() };
        let denied = ToolUse { denied: true, is_error: false, ..failed.clone() };
        let theirs =
            ToolUse { name: "Agent".into(), sub: vec![call("Skill", &json!({ "skill": "y" }))], ..ToolUse::default() };
        session.entries = vec![reply(vec![Block::Tool(failed), Block::Tool(denied), Block::Tool(theirs)])];
        assert_eq!(loaded(&session), []);
    }

    #[test]
    fn a_skill_says_who_asked_for_it_and_how_long_ago() {
        let mut session = Session::new("a");
        let listed = ["fstack-extras:cleanup", "pdf"].map(|name| ContextPart::new(name, 100));
        session.context = vec![
            ContextPart::new("Messages", 9_000),
            ContextPart { parts: listed.into(), ..ContextPart::new(ContextPart::SKILLS, 200) },
        ];
        assert_eq!(super::listed(&session).collect::<Vec<_>>(), ["fstack-extras:cleanup", "pdf"]);
        session.entries = vec![
            // Claude Code expands a skill it lists by itself; a command of its own is no skill.
            user("  /cleanup the panel"),
            reply(Vec::new()),
            user("/compact"),
            // The agent loads one on its own, then the one the user asked for, twice.
            user("Fill in the form"),
            reply(vec![call("Skill", &json!({ "skill": "docx" }))]),
            user("/pdf form.pdf"),
            reply(vec![call("skill", &json!({ "name": "PDF" })), call("Read", &json!({ "path": "lib/pdf/SKILL.md" }))]),
        ];
        let held = [
            ("pdf".to_owned(), true, 0, 3),
            ("docx".to_owned(), false, 1, 1),
            ("fstack-extras:cleanup".to_owned(), true, 3, 1),
        ];
        assert_eq!(seen(&session), held);

        // An API engine's summary replaces the messages the instructions were in.
        session.entries.push(Entry::Summary { text: "So far.".into() });
        assert_eq!(seen(&session), []);
        session.entries.push(reply(vec![call("skill", &json!({ "name": "docx" }))]));
        assert_eq!(seen(&session), [("docx".to_owned(), false, 0, 1)]);
    }

    #[test]
    fn hostile_names_and_paths_are_not_skills() {
        for path in ["SKILL.md", "/SKILL.md", "a/../SKILL.md", "a/*/SKILL.md", "a/$(rm)/SKILL.md", "a/b/skill.txt", ""]
        {
            assert_eq!(of_path(path), None, "{path}");
        }
        assert_eq!(of_path("skills/web-design/SKILL.md"), Some("web-design"));
        let mut session = Session::new("a");
        let long = "x".repeat(10_000);
        let calls = (0..200).map(|n| call("Skill", &json!({ "skill": format!("{long}{n}") }))).collect();
        session.entries = vec![reply(calls)];
        let held = loaded(&session);
        assert_eq!(held.len(), 1, "cut to the same name, they are one");
        assert_eq!((held[0].name.chars().count(), held[0].times), (LONGEST, 200));
        let calls = (0..200).map(|n| call("Skill", &json!({ "skill": format!("s{n}") }))).collect();
        session.entries = vec![reply(calls)];
        assert_eq!(loaded(&session).len(), MOST);
    }
}
