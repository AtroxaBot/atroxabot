//! What keeps a lead's sessions apart: the facts it needs to divide work well and to mean the right session,
//! which the app knows for certain and the lead would have to look up, or guess.
//!
//! * A session is meant by its id, or by what it is called where only one is ([`Shell::named_session`]); one the
//!   user names with an `@` comes with its id ([`Shell::mentioned`]). Every answer about one says its title and
//!   folder ([`Shell::called`]), so a call on the wrong one is seen at once.
//! * Who else works in a folder is said as a session starts there ([`Shell::company`]), and which files a turn
//!   changed as it ends, with who else changed them ([`Shell::changes_told`]). Nothing is forbidden: whether two
//!   get in each other's way is for the lead to judge.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use atroxabot_core::{Session, SessionSummary, notes};

use super::Shell;
use super::change;
use super::lead::{Card, in_line};

/// Most files, and most sessions, that are named; the rest are counted.
const NAMED: usize = 8;

/// The files a session changed since the app was started.
#[derive(Debug, Default)]
pub(super) struct Changes {
    /// All of them: what tells one from another ([`notes::key`] of its place in the project) and its name there.
    all: BTreeMap<String, String>,
    /// Those of its last turn, by the same.
    last: Vec<String>,
}

/// Where `path`, which `session` changed, is in the project itself: a file in a worktree is the one it stands
/// for there. What tells it from others, and its name within the session's folder.
fn placed(session: &Session, path: &str) -> (String, String) {
    let there = session.folder().join(path);
    let tree = session.worktree.as_ref().filter(|tree| tree.made());
    let there = match tree.and_then(|tree| there.strip_prefix(&tree.path).ok().map(|inside| (tree, inside))) {
        Some((tree, inside)) => Path::new(&tree.repo).join(inside),
        None => there,
    };
    let origin = session.origin();
    let name = there.strip_prefix(&origin).ok().filter(|_| !origin.is_empty()).unwrap_or(&there);
    (notes::key(&there.display().to_string()), name.display().to_string().replace('\\', "/"))
}

/// `names`, the first few, and how many more there are.
fn some_of(names: &[&str]) -> String {
    let mut out = names.iter().take(NAMED).copied().collect::<Vec<_>>().join(", ");
    if names.len() > NAMED {
        let _ = write!(out, " and {} more", names.len() - NAMED);
    }
    out
}

/// Whether one of the folders `a` and `b` ([`notes::key`]) is the other, or in it.
fn overlap(a: &str, b: &str) -> bool {
    let inside = |inner: &str, outer: &str| {
        inner.strip_prefix(outer).is_some_and(|rest| rest.is_empty() || rest.starts_with('/') || outer.ends_with('/'))
    };
    !a.is_empty() && !b.is_empty() && (inside(a, b) || inside(b, a))
}

impl Shell {
    /// The session of the agent of the lead `lead` that is meant by `asked`: its id, or the title only one has.
    /// What is neither stays as it is, for whoever looks it up to say so.
    pub(super) fn named_session(&self, lead: &str, asked: &str) -> Result<String, String> {
        if self.sessions.iter().any(|known| known.id == asked) {
            return Ok(asked.to_owned());
        }
        let agent = self.threads.get(lead).map(|thread| thread.session.agent.as_str()).unwrap_or_default();
        let title = asked.trim_start_matches('@').trim_matches('"').trim();
        match self.titled(agent, title).as_slice() {
            [one] => Ok(one.id.clone()),
            [] => Ok(asked.to_owned()),
            several => {
                let ids: Vec<&str> = several.iter().map(|known| known.id.as_str()).collect();
                Err(format!("{} sessions are called that: name one by its id ({})", ids.len(), ids.join(", ")))
            }
        }
    }

    /// The sessions of `agent` called `title`, its lead left out.
    pub(super) fn titled(&self, agent: &str, title: &str) -> Vec<&SessionSummary> {
        let title = title.to_lowercase();
        let is = |known: &&SessionSummary| {
            !known.lead && known.agent == agent && !title.is_empty() && known.title.to_lowercase() == title
        };
        self.sessions.iter().filter(is).collect()
    }

    /// `session` in words that tell it from every other: its title and its folder.
    pub(super) fn called(&self, session: &str) -> String {
        let Some(known) = self.sessions.iter().find(|known| known.id == session) else { return session.to_owned() };
        let folder = if known.folder.is_empty() { "in no folder" } else { &known.folder };
        format!("\"{}\" ({folder})", known.title)
    }

    /// What goes before a message of the user's to the lead `lead` that names sessions with an `@`: which they
    /// are. Empty when it names none.
    pub(super) fn mentioned(&self, lead: &str, text: &str) -> String {
        let agent = self.threads.get(lead).map(|thread| thread.session.agent.as_str()).unwrap_or_default();
        if !text.contains('@') {
            return String::new();
        }
        let named = |known: &&SessionSummary| {
            let ends = |rest: &str| !rest.chars().next().is_some_and(char::is_alphanumeric);
            let bare = !known.title.contains(char::is_whitespace);
            !known.lead
                && known.agent == agent
                && !known.title.is_empty()
                && (text.contains(&format!("@\"{}\"", known.title))
                    || bare && text.split(&format!("@{}", known.title)).skip(1).any(ends))
        };
        let mut out = String::new();
        for known in self.sessions.iter().filter(named).take(NAMED) {
            let folder = if known.folder.is_empty() { "in no folder" } else { &known.folder };
            let _ =
                write!(out, "\n- \"{}\" is id: {}, {folder}, {}", known.title, known.id, self.standing_words(known));
        }
        if out.is_empty() { out } else { format!("(The sessions the user names, from the app:{out})") }
    }

    /// Who else works where the new session `new` of the lead `lead` starts, for the lead to read; empty when
    /// nobody does.
    pub(super) fn company(&self, lead: &str, new: &Session) -> String {
        let place = notes::key(&new.workdir);
        let works = |known: &&SessionSummary| {
            let at_work = |known: &SessionSummary| {
                let thread = self.threads.get(&known.id);
                thread.is_some_and(|thread| thread.busy || thread.desk.due || !thread.asks.is_empty())
            };
            known.agent == new.agent
                && !known.lead
                && known.id != new.id
                && overlap(&place, &notes::key(&known.folder))
                && (at_work(known) || in_line(known, lead))
        };
        // Each by its title and id, and whether it is in a worktree: one that is yet to start says so itself.
        let mut others: Vec<(&str, &str, bool)> = (self.sessions.iter().filter(works))
            .map(|known| {
                let wants = self.threads.get(&known.id).is_some_and(|thread| thread.session.worktree.is_some());
                (known.title.as_str(), known.id.as_str(), known.worktree.is_some() || wants)
            })
            .collect();
        // So do the ones the user has yet to say yes to.
        for card in self.threads.get(lead).into_iter().flat_map(|thread| &thread.desk.cards) {
            if let Card::Start(other) = card
                && overlap(&place, &notes::key(&other.workdir))
            {
                others.push((&other.title, &other.id, other.worktree.is_some()));
            }
        }
        if others.is_empty() {
            return String::new();
        }
        let mut out = String::from("\nAlso at work there, or about to be:");
        for (title, id, apart) in others.iter().take(NAMED) {
            let how = if *apart { "in a worktree of its own" } else { "in the folder itself" };
            let _ = write!(out, "\n- \"{title}\", id: {id}, {how}");
        }
        // In worktrees they meet when they are merged; without, on the disk.
        if new.worktree.is_none() && others.iter().any(|(.., apart)| !apart) {
            out.push_str(
                "\nThese change the same files on the disk: be sure they are at different ones, or have one wait for the \
                 other.",
            );
        }
        out
    }

    /// Takes down what the turn of `session` that just ended changed.
    pub(super) fn keep_changes(&mut self, session: &str) {
        let Some(thread) = self.threads.get(session).filter(|thread| thread.session.lead.is_none()) else { return };
        // The notes every session of an agent keeps are no part of its work, and no two get in each other's way there.
        let own = atroxabot_core::Config::dir().map(|dir| notes::key(&dir.display().to_string())).unwrap_or_default();
        let files: Vec<(String, String)> = (change::touched(thread.last_calls()).iter())
            .map(|file| placed(&thread.session, &file.path))
            .filter(|(key, _)| !overlap(key, &own))
            .collect();
        if files.is_empty() && !self.changes.contains_key(session) {
            return;
        }
        let kept = self.changes.entry(session.to_owned()).or_default();
        kept.last = files.iter().map(|(key, _)| key.clone()).collect();
        kept.all.extend(files);
    }

    /// What the last turn of `session` changed, for its lead, and which other sessions changed the same files
    /// where theirs and its changes have yet to meet. Empty when it changed nothing.
    pub(super) fn changes_told(&self, session: &str) -> String {
        let Some(changes) = self.changes.get(session).filter(|changes| !changes.last.is_empty()) else {
            return String::new();
        };
        let names: Vec<&str> = changes.last.iter().filter_map(|key| changes.all.get(key)).map(String::as_str).collect();
        let mut out = some_of(&names);
        let Some(own) = self.sessions.iter().find(|known| known.id == session) else { return out };
        let tree = |known: &SessionSummary| known.worktree.as_ref().map(|tree| tree.path.clone());
        for known in self.sessions.iter().filter(|known| known.agent == own.agent && known.id != session) {
            let Some(theirs) = self.changes.get(&known.id) else { continue };
            let works = self.threads.get(&known.id).is_some_and(|thread| thread.busy);
            // One after the other in one folder, they met already.
            if tree(known) == tree(own) && !works {
                continue;
            }
            // A worktree that was made and is gone was merged, or thrown away.
            if tree(known).is_some_and(|path| !path.is_empty() && !Path::new(&path).exists()) {
                continue;
            }
            let both: Vec<&str> = changes
                .all
                .iter()
                .filter(|(key, _)| theirs.all.contains_key(*key))
                .map(|(_, name)| name.as_str())
                .collect();
            if !both.is_empty() {
                let _ = write!(
                    out,
                    "\ncareful: \"{}\" (id: {}) changed these too, {}: {}",
                    known.title,
                    known.id,
                    match tree(known) {
                        theirs if theirs == tree(own) => "and is at work there",
                        Some(_) => "in a worktree of its own",
                        None => "in the folder itself",
                    },
                    some_of(&both)
                );
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use atroxabot_core::{AgentEvent, SessionSummary, ToolUse, lead};
    use serde_json::json;

    use super::super::lead::tests::{at_work, begun, calls, ends, sent, starts};
    use super::*;

    /// `session` changes `file` in its folder.
    fn edits(shell: &mut Shell, session: &str, file: &str) {
        let input = json!({ "file_path": std::env::temp_dir().join(file), "old_string": "a", "new_string": "b" });
        let id = format!("{session}-{file}");
        let call = ToolUse { id: id.clone(), name: "Edit".into(), input: input.to_string(), ..ToolUse::default() };
        shell.agent_event(session, AgentEvent::ToolCall(call), &mut Vec::new());
        let done = AgentEvent::ToolResult { id, output: "ok".into(), is_error: false };
        shell.agent_event(session, done, &mut Vec::new());
    }

    #[test]
    fn news_says_what_was_changed_and_who_else_changed_it() {
        let (mut shell, lead, first) = at_work();
        let second = starts(&mut shell, &lead, "Docs");
        ends(&mut shell, &lead);
        edits(&mut shell, &first, "a.rs");
        edits(&mut shell, &first, "b.rs");
        let notes = atroxabot_core::Config::dir().expect("a home").join("memory").join("notes.md");
        edits(&mut shell, &first, &notes.display().to_string());
        let told = sent(&ends(&mut shell, &first))[0].3.clone();
        assert!(told.contains("edited: a.rs, b.rs\n") && !told.contains("careful"), "{told}");
        assert!(told.contains(&format!("folder: {}", std::env::temp_dir().display())), "{told}");
        ends(&mut shell, &lead);
        // Another at work in the same folder, on the same file.
        calls(&mut shell, &lead, lead::MESSAGE, &json!({ "session": first, "text": "Once more" })).0.expect("sent");
        edits(&mut shell, &second, "b.rs");
        let told = sent(&ends(&mut shell, &second))[0].3.clone();
        assert!(told.contains("careful: \"Parser\"") && told.contains("is at work there: b.rs"), "{told}");
        // In a worktree of its own it is as well, until that is merged and gone.
        let there = |shell: &mut Shell, path: String| {
            let known = shell.sessions.iter_mut().find(|known| known.id == first).expect("the first");
            known.worktree = Some(atroxabot_core::Worktree { path, ..atroxabot_core::Worktree::default() });
            shell.changes_told(&second)
        };
        assert!(there(&mut shell, std::env::temp_dir().display().to_string()).contains("in a worktree of its own"));
        assert_eq!(there(&mut shell, std::env::temp_dir().join("gone-tree").display().to_string()), "b.rs");
        // A turn that changed nothing says nothing of what an earlier one did.
        ends(&mut shell, &lead);
        assert!(!sent(&ends(&mut shell, &first))[0].3.contains("edited:"));
    }

    #[test]
    fn a_session_is_meant_by_its_title_where_only_one_has_it() {
        let (mut shell, lead) = begun();
        let read = |shell: &Shell, name: &str| shell.named_session(&lead, name);
        assert_eq!(read(&shell, "one").as_deref(), Ok("one"));
        assert_eq!(read(&shell, "@\"session TWO\"").as_deref(), Ok("two"));
        assert_eq!(read(&shell, "Session far").as_deref(), Ok("Session far"), "another agent's is not found");
        let twin = SessionSummary { id: "twin".into(), title: "Session one".into(), ..shell.sessions[0].clone() };
        shell.sessions.push(SessionSummary { lead: false, ..twin });
        assert!(read(&shell, "Session one").is_err_and(|why| why.contains("twin")), "never a guess between two");
    }

    #[test]
    fn the_sessions_the_user_names_are_told_by_their_id() {
        let (mut shell, lead) = begun();
        assert!(shell.mentioned(&lead, "Is Session one done?").is_empty());
        let told = shell.mentioned(&lead, "How far is @\"Session one\"? Not @\"Session far\".");
        assert!(told.contains("is id: one") && told.contains("idle") && !told.contains("far"), "{told}");
        ends(&mut shell, &lead);
        let mut actions = Vec::new();
        shell.send("Check on @\"Session two\"", false, Vec::new(), &mut actions);
        let went = sent(&actions);
        assert!(went[0].2 == "Check on @\"Session two\"" && went[0].3.contains("is id: two"), "{went:?}");
    }

    #[test]
    fn who_else_works_there_is_said_as_a_session_starts() {
        let (mut shell, lead, first) = at_work();
        let start = |shell: &mut Shell, title: &str| {
            calls(shell, &lead, lead::START, &json!({ "title": title, "brief": "Do it" })).0.expect("started")
        };
        let said = start(&mut shell, "Docs");
        assert!(said.contains(&format!("\"Parser\", id: {first}")) && said.contains("different ones"), "{said}");
        // The ones the user has yet to say yes to are counted too.
        let (mut shell, lead) = begun();
        starts(&mut shell, &lead, "Parser");
        let said = calls(&mut shell, &lead, lead::START, &json!({ "title": "Docs", "brief": "Do it" })).0;
        assert!(said.is_ok_and(|said| said.contains("\"Parser\"")));
    }

    #[test]
    fn a_file_is_the_same_in_a_worktree_and_in_the_folder_it_stands_for() {
        let base = std::env::temp_dir();
        let (repo, tree) = (base.join("project"), base.join("trees").join("project-1"));
        let mut session = Session { workdir: repo.display().to_string(), ..Session::default() };
        let direct = placed(&session, &repo.join("src").join("a.rs").display().to_string());
        assert_eq!(direct.1, "src/a.rs");
        assert_eq!(placed(&session, "src/a.rs"), direct, "named from its folder");
        session.workdir = tree.display().to_string();
        session.worktree = Some(atroxabot_core::Worktree {
            repo: repo.display().to_string(),
            path: tree.display().to_string(),
            ..atroxabot_core::Worktree::default()
        });
        assert_eq!(placed(&session, &tree.join("src").join("a.rs").display().to_string()), direct);
    }

    #[test]
    fn folders_overlap_when_one_is_in_the_other() {
        assert!(overlap("/work/a", "/work/a") && overlap("/work/a/src", "/work/a") && overlap("/", "/work"));
        assert!(!overlap("/work/ab", "/work/a") && !overlap("", "/work") && !overlap("/work/a", "/work/b"));
        let many: Vec<String> = (0..11).map(|n| n.to_string()).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert!(some_of(&many).ends_with("7 and 3 more"));
    }
}
