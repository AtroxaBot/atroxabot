//! Pull requests in a conversation: what a tool call did to one, read from
//! the call itself so that the conversation can show it as a card.
//!
//! Two kinds of call are known: a command that runs GitHub's own `gh`
//! (`gh pr create`, `gh pr merge`, `gh pr close`), whichever engine ran it,
//! and the GitHub MCP server's `create_pull_request` and
//! `merge_pull_request`. Only a call that went well counts, and only what it
//! says is taken: a command is read as a shell would split it (`commands`),
//! never run, and nothing is asked of GitHub here. What a call does not say
//! (the title of a pull request it merged by number) stays empty; the app
//! may ask the user's `gh` for it ([`crate::git::Job::PullNamed`]). A call
//! that does not say which pull request it was about, and nothing before it
//! does either, makes no card ([`PullEvent::tells`]): it would say nothing.
//!
//! A command comes from a model: nothing in it is trusted. What is read of
//! it is bounded in length, in depth ([`DEEPEST`]) and in how far back a
//! conversation is looked through ([`LOOK_BACK`], [`READ`]), and an address
//! is only taken as `https://` with a path that is a pull request's.
//!
//! A card is a claim that something happened, so a call is only believed
//! where it could not have gone well otherwise: `gh pr create` by the page
//! it printed, `gh pr merge` and `gh pr close` (which print nothing) by the
//! call's own success where their failure would have failed it (`set -e`
//! counts), and by what was printed after it where a pipe, an `||` or a
//! later command hid it ([`failed`]). It is still a
//! reading of text: a command built to mislead it can (`false && gh pr
//! merge 5; true` shows a merge), which costs a wrong card and nothing more.

use std::path::Path;

use serde_json::Value;

use crate::git::{PullRequest, PullState};
use crate::session::{Block, ToolUse};

/// The longest input and answer of a call that are read for one.
const MOST: usize = 256 * 1024;
/// Stands in a word for what only the shell that ran it could say (`$NAME`, `$(…)`).
const UNKNOWN: char = '\0';
/// How many earlier tool calls are looked through for the pull request a call meant, and how
/// much of their inputs is read for it: a card costs this at most, however long the session.
const LOOK_BACK: usize = 2000;
const READ: usize = 2 * 1024 * 1024;
/// How deep quotes within commands within quotes are followed; what lies deeper is not read.
const DEEPEST: usize = 24;

/// Where a `gh` command looked for a pull request it named by its number, or not at all.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Place {
    /// In the session's folder.
    #[default]
    Here,
    /// In another folder, which the command moved to first: as it wrote it.
    Dir(String),
    /// There is no telling: a folder or a repository only the shell knew.
    Unknown,
}

/// What a tool call did to a pull request, as far as the call says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullEvent {
    /// How the call left it: opened (as a draft or not), merged or closed.
    pub state: PullState,
    /// Its number in the repository; 0 when the call did not say.
    pub number: u64,
    /// Its repository as `owner/name`; empty when the call did not say.
    pub repo: String,
    /// Its title; empty when the call did not say.
    pub title: String,
    /// Its page (always `https://`); empty when the call did not say.
    pub url: String,
    /// What the user's `gh` finds it by where more is to be known of it:
    /// its page, its number or its branch, as the call named it. Empty when
    /// the call named none (it meant the branch checked out).
    pub named: String,
    /// Where `gh` looked for it.
    pub place: Place,
}

impl PullEvent {
    /// Whether the card it makes still misses something.
    #[must_use]
    pub fn wants(&self) -> bool {
        self.title.is_empty() || self.url.is_empty()
    }

    /// What the user's `gh` is to be asked about, from the session's folder, for what the card
    /// misses: nothing unless that reaches the pull request the call was about and GitHub only.
    /// A page is asked about on GitHub's own hosts alone (an address is the agent's words, and
    /// `gh` goes wherever one points); a number or a branch only where the command ran in the
    /// session's folder, which is where `gh` is asked.
    #[must_use]
    pub fn ask(&self) -> Option<&str> {
        if !self.wants() || self.named.is_empty() {
            return None;
        }
        let asked = match self.named.strip_prefix("https://") {
            Some(rest) => rest.split('/').next().is_some_and(is_github),
            None => self.place == Place::Here,
        };
        asked.then_some(self.named.as_str())
    }

    /// Whether it says which pull request it is: by its number, or by the branch it was named
    /// by. One that says neither (the branch checked out was merged, and nothing tells which
    /// that was) makes no card: there is nothing a card could say of it, or open.
    #[must_use]
    pub fn tells(&self) -> bool {
        self.number > 0 || !self.named.is_empty()
    }

    /// The branch it was named by, while that is all that is known of it.
    #[must_use]
    pub fn branch(&self) -> Option<&str> {
        (self.number == 0 && !self.named.is_empty()).then_some(self.named.as_str())
    }

    /// Whether `before`, an earlier call, was about the same repository as far as either says:
    /// by name where both name it, else by having looked in the same place.
    fn beside(&self, before: &Self) -> bool {
        if !self.repo.is_empty() && !before.repo.is_empty() {
            return self.repo == before.repo;
        }
        self.place != Place::Unknown && self.place == before.place
    }

    /// Whether it settled `open`, which the same command opened before it for the branch checked
    /// out: by having named none, which means that branch's (an agent that opens and merges in one
    /// go cannot name it: its number is not known before the command runs), or by its number.
    fn settles(&self, open: &Self) -> bool {
        let same = if self.number == 0 { self.named.is_empty() } else { self.number == open.number };
        same && self.beside(open)
    }

    /// Takes what it does not say itself from the call before it in the
    /// conversation that was about the same pull request. `earlier` are the
    /// conversation's blocks before the call, the newest first.
    ///
    /// A call that named none (`gh pr merge`, for the branch checked out)
    /// meant the one pull request the conversation opened and has not
    /// settled since. With none or several of those it would be a guess,
    /// and a card that names the wrong one is worse than one that names
    /// none: it is left unknown.
    ///
    /// Only a call about the same repository counts ([`PullEvent::beside`]): a number means
    /// another pull request in every other one. `folder` is the session's.
    pub fn follow<'a>(&mut self, earlier: impl Iterator<Item = &'a Block>, folder: &Path) {
        let calls = earlier
            .take(8 * LOOK_BACK)
            .filter_map(|block| if let Block::Tool(call) = block { Some(call) } else { None });
        let unnamed = self.number == 0 && self.named.is_empty();
        // Going back: the numbers settled later on, and the one still open the call may have meant.
        let (mut settled, mut open, mut several) = (Vec::new(), None::<PullEvent>, false);
        let mut read = 0;
        for call in calls.take(LOOK_BACK) {
            // What is read of a call: its input, and of one that may be about a pull request what it printed.
            let told = call.name.to_ascii_lowercase().ends_with("_pull_request") || mentions(&call.input);
            let printed = if told { call.output.as_ref().map_or(0, String::len) } else { 0 };
            read += call.input.len().min(MOST) + printed.min(MOST);
            if read > READ {
                break;
            }
            let Some(before) = event(call, folder).filter(|before| self.beside(before)) else { continue };
            if !unnamed {
                if self.number == before.number {
                    self.take(before);
                    return;
                }
            } else if before.number == 0 {
                // An earlier call that named none settled one too: which, it did not say. Nothing
                // opened before it is known to be open still.
                break;
            } else if !matches!(before.state, PullState::Open | PullState::Draft) {
                settled.push(before.number);
            } else if !settled.contains(&before.number) {
                several |= open.as_ref().is_some_and(|open| open.number != before.number);
                open.get_or_insert(before);
            }
        }
        if let Some(open) = open.filter(|_| !several) {
            self.take(open);
        }
    }

    /// Takes from `before`, a call about the same pull request, what this one does not say.
    fn take(&mut self, before: Self) {
        self.number = before.number;
        for (mine, theirs) in
            [(&mut self.repo, before.repo), (&mut self.title, before.title), (&mut self.url, before.url)]
        {
            if mine.is_empty() {
                *mine = theirs;
            }
        }
        if self.named.is_empty() || !self.url.is_empty() {
            self.named = if self.url.is_empty() { self.number.to_string() } else { self.url.clone() };
        }
    }

    /// Takes what it does not say itself from what `gh` found by [`PullEvent::named`]: never
    /// another pull request's than the one it knows it is about.
    pub fn learn(&mut self, found: &PullRequest) {
        let Some((url, repo, number)) = page(&found.url) else { return };
        if (self.number != 0 && self.number != number) || (!self.repo.is_empty() && self.repo != repo) {
            return;
        }
        (self.number, self.repo, self.url) = (number, repo, url);
        if self.title.is_empty() {
            self.title.clone_from(&found.title);
        }
    }
}

/// What `call` did to a pull request, if it is one that did and it went well. `folder` is the
/// session's: a command that moved elsewhere first looked for its pull request there.
#[must_use]
pub fn event(call: &ToolUse, folder: &Path) -> Option<PullEvent> {
    let output = call.output.as_deref()?;
    if call.is_error || call.denied || call.input.len() > MOST {
        return None;
    }
    let output = clip(output);
    let name = call.name.to_ascii_lowercase();
    let creates = name.ends_with("create_pull_request");
    if creates || name.ends_with("merge_pull_request") {
        let input: Value = serde_json::from_str(&call.input).ok()?;
        return from_mcp(&input, output, creates, name.contains("github"));
    }
    // Most calls are no command that does this: they are told without their input being parsed.
    if !mentions(&call.input) {
        return None;
    }
    let input: Value = serde_json::from_str(&call.input).ok()?;
    let mut steps = match input.get("command")? {
        Value::String(command) => commands(command),
        // Already split, as Codex hands a command on.
        Value::Array(words) => {
            let words = words.iter().filter_map(Value::as_str).map(str::to_owned).collect();
            vec![Step { words, then: Then::Next }]
        }
        _ => return None,
    };
    // A command handed to a shell to run (`bash -lc '…'`, as Codex wraps one) is what that shell reads.
    for _ in 0..2 {
        let Some(inner) = wrapped(&steps) else { break };
        steps = inner;
    }
    // Where the engine says the command ran, when it does.
    let ran_in = ["cwd", "workdir"].iter().find_map(|key| input.get(*key).and_then(Value::as_str));
    from_steps(&steps, output, ran_in.map_or(Place::Here, |dir| place_of(&Place::Here, dir, folder)), folder)
}

/// Whether a call's input could hold a `gh pr` command that opens, merges or closes: the two
/// words `pr` and what it does, with nothing but quotes and blanks between them.
fn mentions(input: &str) -> bool {
    const VERBS: [&str; 4] = ["create", "new", "merge", "close"];
    input.contains("gh")
        && input.match_indices("pr").any(|(at, _)| {
            let after = &input[at + 2..];
            let rest = after.trim_start_matches([' ', '\t', '"', '\'', ',', '\\']);
            rest.len() < after.len() && VERBS.iter().any(|verb| rest.starts_with(verb))
        })
}

/// The commands of one that only hands them to a shell: `bash -lc '…'`, `sh -c "…"`,
/// `powershell -Command "…"`, `cmd /c …`. A script is one word, read as that shell reads it;
/// several words are a command's own already.
fn wrapped(steps: &[Step]) -> Option<Vec<Step>> {
    let [Step { words, .. }] = steps else { return None };
    let (program, args) = words.split_first()?;
    let program = program.rsplit(['/', '\\']).next().unwrap_or_default().to_ascii_lowercase();
    let program = program.strip_suffix(".exe").unwrap_or(&program);
    let runs = |flag: &str| match program {
        "bash" | "sh" | "zsh" | "dash" | "ksh" | "fish" => {
            flag.starts_with('-') && !flag.starts_with("--") && flag.ends_with('c')
        }
        "pwsh" | "powershell" => flag.eq_ignore_ascii_case("-command") || flag.eq_ignore_ascii_case("-c"),
        "cmd" => flag.eq_ignore_ascii_case("/c"),
        _ => false,
    };
    let at = args.iter().position(|flag| runs(flag))?;
    match &args[at + 1..] {
        [] => None,
        [script] => Some(commands(script)),
        words => Some(vec![Step { words: words.to_vec(), then: Then::Next }]),
    }
}

/// Where a command looked that stood at `from` and moved to `dir`: the session's `folder` still
/// when `dir` is it or lies in it. A folder named from where the command stood is followed from
/// there: once elsewhere, it stays elsewhere.
fn place_of(from: &Place, dir: &str, folder: &Path) -> Place {
    // Slashes one way, a drive written as Windows does (Git Bash says `/c/Dev`), nothing at the end.
    let plain = |path: &str| {
        let path = path.trim().replace('\\', "/");
        let path = match path.as_bytes() {
            [b'/', drive, b'/', ..] if drive.is_ascii_alphabetic() && cfg!(windows) => {
                format!("{}:{}", char::from(*drive), &path[2..])
            }
            _ => path,
        };
        let path = path.trim_end_matches('/').to_owned();
        if cfg!(windows) { path.to_ascii_lowercase() } else { path }
    };
    let dir = dir.trim();
    if dir.is_empty() || dir == "-" || dir.starts_with('~') || dir.contains(UNKNOWN) {
        return Place::Unknown;
    }
    let (dir, folder) = (plain(dir), plain(&folder.display().to_string()));
    let absolute = dir.starts_with('/') || dir.as_bytes().get(1) == Some(&b':');
    if absolute {
        let inside = dir == folder || dir.strip_prefix(&folder).is_some_and(|rest| rest.starts_with('/'));
        return if inside { Place::Here } else { Place::Dir(dir) };
    }
    match from {
        // Down from the session's folder is in it still; up from it is told by how it was said.
        Place::Here if !dir.split('/').any(|part| part == "..") => Place::Here,
        Place::Here => Place::Dir(dir),
        Place::Dir(base) => Place::Dir(format!("{base}/{dir}")),
        Place::Unknown => Place::Unknown,
    }
}

/// The folder a command that changes it (`cd`, `pushd`, PowerShell's `Set-Location`) names in
/// its `words` after the program: empty when it names none, or goes by what only the shell knew
/// (`pushd +1`).
fn target(words: &[String]) -> &str {
    let mut words = words.iter().map(String::as_str);
    while let Some(word) = words.next() {
        match word {
            // PowerShell names it by a parameter.
            _ if word.eq_ignore_ascii_case("-path") || word.eq_ignore_ascii_case("-literalpath") => {
                return words.next().unwrap_or_default();
            }
            "--" => return words.next().unwrap_or_default(),
            "-" => return "-",
            _ if word.starts_with('+') => return "",
            _ if word.starts_with('-') => {}
            _ => return word,
        }
    }
    ""
}

/// At most [`MOST`] bytes of `text`, cut between characters.
fn clip(text: &str) -> &str {
    let mut end = text.len().min(MOST);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// The value a word of `words` gives the variable `name` (`NAME=value`), if one does.
fn given<'a>(name: &str, words: &'a [String]) -> Option<&'a str> {
    words.iter().find_map(|word| word.strip_prefix(name).and_then(|value| value.strip_prefix('=')))
}

/// The last thing the commands `steps` did to a pull request with `gh`, given what they
/// printed, starting in `place`.
fn from_steps(steps: &[Step], output: &str, mut place: Place, folder: &Path) -> Option<PullEvent> {
    let mut found = None;
    // The pull request these commands opened themselves and have not settled since, as long as
    // the branch it was opened for is the one checked out.
    let mut opened: Option<PullEvent> = None;
    // The repository `gh` was told to look in for every command after (`export GH_REPO=…`).
    let mut exported: Option<&str> = None;
    // Whether the shell was told to stop at the first command that fails (`set -e`).
    let mut strict = false;
    for (index, Step { words, then }) in steps.iter().enumerate() {
        // `FOO=bar gh …`, `/usr/bin/gh …`, `gh.exe …`.
        let Some(at) = words.iter().position(|word| !is_assignment(word)) else { continue };
        let program = words[at].rsplit(['/', '\\']).next().unwrap_or_default();
        match program.to_ascii_lowercase().as_str() {
            // From here on it looks elsewhere.
            "cd" | "chdir" | "pushd" | "set-location" | "sl" | "push-location" => {
                place = place_of(&place, target(&words[at + 1..]), folder);
                continue;
            }
            "popd" | "pop-location" => {
                place = Place::Unknown;
                continue;
            }
            "export" => {
                exported = given("GH_REPO", &words[at + 1..]).or(exported);
                continue;
            }
            "set" => {
                strict = stops(&words[at + 1..]).unwrap_or(strict);
                continue;
            }
            // Another branch may be checked out from here on.
            "git" | "git.exe" if words[at + 1..].iter().any(|word| word == "checkout" || word == "switch") => {
                opened = None;
                continue;
            }
            _ => {}
        }
        if !(program == "gh" || program.eq_ignore_ascii_case("gh.exe")) {
            continue;
        }
        let [kind, verb, args @ ..] = &words[at + 1..] else { continue };
        if kind != "pr" {
            continue;
        }
        if verb == "checkout" {
            opened = None;
        }
        // Whether the call would have failed had this command: nothing after it hides how it ended,
        // or the shell would have stopped right there.
        let told =
            (strict && *then == Then::Next) || steps[index..steps.len() - 1].iter().all(|step| step.then == Then::And);
        let repo = given("GH_REPO", &words[..at]).or(exported);
        let event = match verb.as_str() {
            "create" | "new" => created(args, output, repo),
            "merge" => settled(args, output, PullState::Merged, repo),
            "close" => settled(args, output, PullState::Closed, repo),
            _ => None,
        };
        let Some(mut event) = event else { continue };
        // Told which repository, it looked nowhere: only that name says which it was.
        if event.place != Place::Unknown {
            event.place = place.clone();
        }
        if !told && matches!(event.state, PullState::Merged | PullState::Closed) {
            // What was printed before the page of the one it settles came before it: a test run, a push.
            let page = opened.as_ref().filter(|open| event.settles(open)).map(|open| open.url.as_str());
            let after = page.and_then(|page| output.split_once(page)).map_or(output, |(_, after)| after);
            if failed(after) {
                continue;
            }
        }
        if matches!(event.state, PullState::Open | PullState::Draft) {
            opened = Some(event.clone());
        } else if let Some(open) = opened.take_if(|open| event.settles(open)) {
            event.take(open);
        }
        found = Some(event);
    }
    found
}

/// Whether `set` with `args` has the shell stop at the first command that fails (`-e`, `-euo pipefail`,
/// `-o errexit`), or no longer does (`+e`); `None` when it says neither.
fn stops(args: &[String]) -> Option<bool> {
    let mut stops = None;
    let mut named = None;
    for arg in args {
        if let Some(on) = named.take() {
            if arg == "errexit" {
                stops = Some(on);
            }
            continue;
        }
        let (on, letters) = match (arg.strip_prefix('-'), arg.strip_prefix('+')) {
            // What follows is no option.
            (Some("-"), _) | (None, None) => break,
            (Some(letters), _) => (true, letters),
            (None, Some(letters)) => (false, letters),
        };
        if letters.contains('e') {
            stops = Some(on);
        }
        // The name of an option is the next word, also after other letters (`-eo pipefail`).
        named = letters.ends_with('o').then_some(on);
    }
    stops
}

/// Whether what a command printed says that `gh` did not do what it was asked. `gh` prints
/// nothing when it merges or closes unseen, so where its failure would not have failed the
/// call (`… | tail`, `… || true`), words of failure are all there is to go by.
fn failed(output: &str) -> bool {
    const SIGNS: [&str; 14] = [
        "error",
        "failed",
        "fatal",
        "rejected",
        "denied",
        "not mergeable",
        "no pull requests found",
        "could not",
        "cannot",
        "not found",
        "graphql:",
        "http 4",
        "http 5",
        "gh auth login",
    ];
    // What it says to a person when it did: "Merged pull request owner/name#12 (Its title)".
    if said(output).is_some() {
        return false;
    }
    // A test run that went well counts its failures too.
    let printed = output.to_ascii_lowercase().replace(" 0 failed", "");
    SIGNS.iter().any(|sign| printed.contains(sign))
}

/// Whether `word` sets a variable for the command after it (`GH_TOKEN=x`).
fn is_assignment(word: &str) -> bool {
    let name = word.split('=').next().unwrap_or_default();
    word.contains('=') && !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// A flag as it was written: by its name (`--title`), or by its letter (`-t`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Flag<'a> {
    Long(&'a str),
    Short(char),
}

/// The arguments of a `gh` command, told apart: its flags (each with its
/// value, for one of `valued`) and what stands by itself.
struct Args<'a> {
    flags: Vec<(Flag<'a>, &'a str)>,
    plain: Vec<&'a str>,
}

impl<'a> Args<'a> {
    /// Reads `words` as `gh` does. `valued` are the flags that take a value, by name and by
    /// letter: a value stands after its flag or on it (`--repo=a/b`, `-Ra/b`, `-R=a/b`), so its
    /// letters are never read as flags; letters written together are each a flag (`-sd`), up to
    /// the one that takes a value.
    fn of(words: &'a [String], valued: &[&str]) -> Self {
        let takes = |letter: char| valued.iter().any(|flag| !flag.starts_with("--") && flag[1..].chars().eq([letter]));
        let mut args = Self { flags: Vec::new(), plain: Vec::new() };
        let mut words = words.iter().map(String::as_str);
        while let Some(word) = words.next() {
            if word == "--" {
                args.plain.extend(words.by_ref());
            } else if word.starts_with("--") {
                let (name, value) = match word.split_once('=') {
                    Some(given) => given,
                    None if valued.contains(&word) => (word, words.next().unwrap_or_default()),
                    None => (word, ""),
                };
                args.flags.push((Flag::Long(name), value));
            } else if let Some(letters) = word.strip_prefix('-').filter(|letters| !letters.is_empty()) {
                for (at, letter) in letters.char_indices() {
                    if takes(letter) {
                        let rest = &letters[at + letter.len_utf8()..];
                        let value = if rest.is_empty() { words.next().unwrap_or_default() } else { rest };
                        args.flags.push((Flag::Short(letter), value.strip_prefix('=').unwrap_or(value)));
                        break;
                    }
                    args.flags.push((Flag::Short(letter), ""));
                }
            } else {
                args.plain.push(word);
            }
        }
        args
    }

    /// What the flag (by its name or its letter) was given; empty when it
    /// was not, or when only the shell knew its value.
    fn value(&self, long: &str, short: char) -> &'a str {
        let named = |flag: Flag| flag == Flag::Long(long) || flag == Flag::Short(short);
        let given = self.flags.iter().find(|(flag, _)| named(*flag)).map_or("", |(_, value)| value);
        if given.contains(UNKNOWN) { "" } else { given.trim() }
    }

    /// Whether the flag was given: by its name, or by its letter if it has one.
    fn has(&self, long: &str, short: Option<char>) -> bool {
        self.flags
            .iter()
            .any(|(flag, _)| *flag == Flag::Long(long) || short.is_some_and(|short| *flag == Flag::Short(short)))
    }
}

/// `gh pr create`: the page it printed says which one it made. `env` is the repository it was
/// told of by `GH_REPO`, if it was.
fn created(args: &[String], output: &str, env: Option<&str>) -> Option<PullEvent> {
    const VALUED: [&str; 24] = [
        "--title",
        "-t",
        "--body",
        "-b",
        "--body-file",
        "-F",
        "--base",
        "-B",
        "--head",
        "-H",
        "--assignee",
        "-a",
        "--reviewer",
        "-r",
        "--label",
        "-l",
        "--milestone",
        "-m",
        "--project",
        "-p",
        "--template",
        "-T",
        "--repo",
        "-R",
    ];
    let args = Args::of(args, &VALUED);
    // In the browser, or only said what it would do: nothing was made.
    if args.has("--web", Some('w')) || args.has("--dry-run", None) {
        return None;
    }
    // The page of one that was there already is no page of one it made.
    if output.contains("already exists") {
        return None;
    }
    let (url, repo, number) = page(output)?;
    // Told which repository, it did not look where the command stood.
    let told = env.is_some() || args.has("--repo", Some('R'));
    Some(PullEvent {
        state: if args.has("--draft", Some('d')) { PullState::Draft } else { PullState::Open },
        number,
        repo,
        title: args.value("--title", 't').to_owned(),
        named: url.clone(),
        url,
        place: if told { Place::Unknown } else { Place::Here },
    })
}

/// `gh pr merge` and `gh pr close`, which say nothing when no person runs
/// them: the pull request is the one the command named.
fn settled(args: &[String], output: &str, state: PullState, env: Option<&str>) -> Option<PullEvent> {
    const VALUED: [&str; 13] = [
        "--body",
        "-b",
        "--body-file",
        "-F",
        "--subject",
        "-t",
        "--match-head-commit",
        "--author-email",
        "-A",
        "--comment",
        "-c",
        "--repo",
        "-R",
    ];
    let args = Args::of(args, &VALUED);
    // Merging by itself later is not merged, and may never be.
    if args.has("--auto", None) || args.has("--disable-auto", None) {
        return None;
    }
    let mut event = PullEvent {
        state,
        number: 0,
        repo: String::new(),
        title: String::new(),
        url: String::new(),
        named: String::new(),
        place: Place::Here,
    };
    // The repository it was told to look in, by its flag or else by `GH_REPO`.
    let flagged = args.has("--repo", Some('R'));
    let told = if flagged { Some(args.value("--repo", 'R')) } else { env.filter(|name| !name.contains(UNKNOWN)) };
    let there = told.and_then(repository);
    if flagged || env.is_some() {
        // Not where the command stood; and where a name is none, there is no telling where.
        event.place = Place::Unknown;
    }
    let named = args.plain.first().copied().unwrap_or_default();
    if let Some((url, repo, number)) = page(named) {
        (event.url, event.repo, event.number) = (url, repo, number);
    } else if let Ok(number) = named.trim_start_matches('#').parse::<u64>() {
        event.number = number;
        if let Some((host, repo)) = there {
            event.url = format!("https://{host}/{repo}/pull/{number}");
            event.repo = repo;
        }
    } else if is_branch(named) {
        named.clone_into(&mut event.named);
    } else if !named.is_empty() {
        // Named by something only the shell knew: there is no telling which one it was.
        return None;
    }
    // Run by a person, `gh` says what it did: "Merged pull request owner/name#12 (Its title)".
    if let Some((repo, number, title)) = said(output)
        && (event.number == 0 || event.number == number)
    {
        event.number = number;
        event.title = title;
        if event.repo.is_empty() {
            event.repo = repo;
        }
    }
    if event.named.is_empty() {
        event.named =
            if event.url.is_empty() && event.number > 0 { event.number.to_string() } else { event.url.clone() };
    }
    Some(event)
}

/// A server's `create_pull_request` or `merge_pull_request`. Other servers than GitHub's have
/// tools of these names (`github` says whether this one is GitHub's): an address is made up
/// for GitHub's alone, and any other is believed only by the page it answered with.
fn from_mcp(input: &Value, output: &str, creates: bool, github: bool) -> Option<PullEvent> {
    let text = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or_default().trim();
    let answer: Value = serde_json::from_str(output).unwrap_or(Value::Null);
    let given = (text("owner"), text("repo"));
    let repo = (is_name(given.0) && is_name(given.1)).then(|| format!("{}/{}", given.0, given.1));
    let (state, number) = if creates {
        let draft = input.get("draft").and_then(Value::as_bool).unwrap_or(false);
        (if draft { PullState::Draft } else { PullState::Open }, answer.get("number").and_then(Value::as_u64))
    } else {
        if answer.get("merged").and_then(Value::as_bool) == Some(false) {
            return None;
        }
        let number = ["pullNumber", "pull_number"].iter().find_map(|key| input.get(*key).and_then(Value::as_u64));
        (PullState::Merged, number)
    };
    // The page the server names, or else the one its repository and number make.
    let (url, repo, number) = match (page(output).filter(|_| creates), repo, number) {
        (Some(page), _, _) => page,
        (None, Some(repo), Some(number)) if number > 0 && github => {
            (format!("https://github.com/{repo}/pull/{number}"), repo, number)
        }
        _ => return None,
    };
    let title = text("title").to_owned();
    Some(PullEvent { state, number, repo, title, named: url.clone(), url, place: Place::Unknown })
}

/// The first address of a pull request in `text`: the address, its
/// repository and its number.
fn page(text: &str) -> Option<(String, String, u64)> {
    const SCHEME: &str = "https://";
    let mut rest = text;
    while let Some(at) = rest.find(SCHEME) {
        let address = &rest[at..];
        let end =
            address.find(|c: char| !(c.is_ascii_alphanumeric() || "-._~/:%".contains(c))).unwrap_or(address.len());
        // What may be an address is read once, however many it holds one after the other.
        for inner in address[..end].split(SCHEME).skip(1) {
            let mut parts = inner.split('/');
            if let (Some(host), Some(owner), Some(name), Some("pull"), Some(number)) =
                (parts.next(), parts.next(), parts.next(), parts.next(), parts.next())
                && is_host(host)
                && is_name(owner)
                && is_name(name)
                && let Ok(number) = number.parse::<u64>()
                && number > 0
            {
                let repo = format!("{owner}/{name}");
                return Some((format!("{SCHEME}{host}/{repo}/pull/{number}"), repo, number));
            }
        }
        rest = &address[end.max(SCHEME.len())..];
    }
    None
}

/// What `gh` says it did when a person runs it: the repository, the number
/// and the title of "… pull request owner/name#12 (Its title)".
fn said(output: &str) -> Option<(String, u64, String)> {
    const LEAD: &str = "pull request ";
    let line = output.lines().find(|line| line.contains(LEAD) && line.contains('#'))?;
    let rest = &line[line.find(LEAD)? + LEAD.len()..];
    let (repo, rest) = rest.split_once('#')?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let number = rest[..digits].parse::<u64>().ok().filter(|number| *number > 0)?;
    let title = rest[digits..].trim().strip_prefix('(').and_then(|title| title.rfind(')').map(|end| &title[..end]));
    let repo = repository(repo).map(|(_, repo)| repo).unwrap_or_default();
    Some((repo, number, title.unwrap_or_default().trim().to_owned()))
}

/// The host and `owner/name` of a repository as `gh` takes one: `owner/name` or `host/owner/name`.
fn repository(given: &str) -> Option<(String, String)> {
    let parts: Vec<&str> = given.trim().split('/').collect();
    let (host, owner, name) = match parts.as_slice() {
        [owner, name] => ("github.com", owner, name),
        [host, owner, name] => (*host, owner, name),
        _ => return None,
    };
    (is_host(host) && is_name(owner) && is_name(name)).then(|| (host.to_owned(), format!("{owner}/{name}")))
}

/// Whether `text` could be an owner's or a repository's name.
fn is_name(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 100
        && !text.starts_with(['-', '.'])
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
}

/// Whether `text` could be a host's name.
fn is_host(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 253
        && text.contains('.')
        && !text.starts_with(['-', '.'])
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"-.".contains(&b))
}

/// Whether `host` is one of GitHub's own: github.com, or a company's on GitHub's cloud.
#[must_use]
pub fn is_github(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    host == "github.com" || (host.ends_with(".ghe.com") && is_host(&host))
}

/// Whether `text` is a branch's name that is safe to hand `gh` as an argument.
#[must_use]
pub fn is_branch(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 200
        && !text.starts_with('-')
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._/+@".contains(&b))
}

/// `text` as a shell splits it: its commands, each the words it is made of,
/// with quotes taken off. Whatever only the shell could say (a variable, a
/// command run for its output) is one [`UNKNOWN`] in the word it stands in,
/// and what a here-document feeds a command is left out: neither is ever
/// read as words. It is forgiving, never right about everything a shell
/// knows: enough to find a command and its flags.
fn commands(text: &str) -> Vec<Step> {
    let bytes = text.as_bytes();
    let mut all: Vec<Step> = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut word: Option<Vec<u8>> = None;
    // Here-documents announced on this line: their text starts after it.
    let mut waiting: Vec<Vec<u8>> = Vec::new();
    let mut at = 0;
    let end_word = |word: &mut Option<Vec<u8>>, words: &mut Vec<String>| {
        if let Some(word) = word.take() {
            words.push(String::from_utf8_lossy(&word).into_owned());
        }
    };
    while let Some(&byte) = bytes.get(at) {
        at += 1;
        match byte {
            b'\'' => {
                let close = bytes[at..].iter().position(|b| *b == b'\'').map_or(bytes.len(), |close| at + close);
                word.get_or_insert_default().extend_from_slice(&bytes[at..close]);
                at = close + 1;
            }
            b'"' => at = quoted(bytes, at, word.get_or_insert_default(), 0),
            b'\\' => match bytes.get(at) {
                // A line that goes on: neither a word's end nor a command's.
                Some(b'\n') => at += 1,
                Some(b'\r') if bytes.get(at + 1) == Some(&b'\n') => at += 2,
                Some(&next) => {
                    word.get_or_insert_default().push(next);
                    at += 1;
                }
                None => {}
            },
            b'$' | b'`' => {
                at = shells(bytes, at - 1, 0);
                word.get_or_insert_default().push(UNKNOWN as u8);
            }
            b'<' if bytes.get(at) == Some(&b'<') && bytes.get(at + 1) != Some(&b'<') => {
                end_word(&mut word, &mut words);
                let (mark, after) = here_mark(bytes, at + 1);
                waiting.push(mark);
                at = after;
            }
            b'<' | b'>' => {
                // Where it reads from or writes to is no argument: `2>&1`, `> out.txt`.
                if word.as_ref().is_some_and(|word| word.iter().all(u8::is_ascii_digit)) {
                    word = None;
                }
                end_word(&mut word, &mut words);
                while matches!(bytes.get(at), Some(b'<' | b'>' | b'&' | b' ' | b'\t')) {
                    at += 1;
                }
                while bytes.get(at).is_some_and(|b| !b" \t\r\n;|&()".contains(b)) {
                    at += 1;
                }
            }
            b'#' if word.is_none() => {
                at = bytes[at..].iter().position(|b| *b == b'\n').map_or(bytes.len(), |line| at + line);
            }
            b' ' | b'\t' | b'\r' => end_word(&mut word, &mut words),
            b'\n' | b';' | b'|' | b'&' | b'(' | b')' => {
                end_word(&mut word, &mut words);
                let then = match (byte, bytes.get(at)) {
                    (b'&', Some(b'&')) => Then::And,
                    (b'|', Some(b'|')) => Then::Or,
                    (b'|', _) => Then::Pipe,
                    _ => Then::Next,
                };
                if matches!(then, Then::And | Then::Or) {
                    at += 1;
                }
                if !words.is_empty() {
                    all.push(Step { words: std::mem::take(&mut words), then });
                }
                if byte == b'\n' {
                    for mark in waiting.drain(..) {
                        at = here_end(bytes, at, &mark);
                    }
                }
            }
            other => word.get_or_insert_default().push(other),
        }
    }
    end_word(&mut word, &mut words);
    if !words.is_empty() {
        all.push(Step { words, then: Then::Next });
    }
    all
}

/// One command of a line of them, and what joins it to the next.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Step {
    words: Vec<String>,
    then: Then,
}

/// What stands between a command and the one after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Then {
    /// `&&`: the next runs only if this one went well, and the line fails with it.
    And,
    /// `||`: the next runs only if this one failed.
    Or,
    /// `|`: the next reads what this one printed; how this one ended is lost.
    Pipe,
    /// Anything else, or nothing: the next runs whatever this one did.
    Next,
}

/// Reads what stands in double quotes from `at` (after the opening quote)
/// into `word`, and returns where it goes on after the closing one. `depth`
/// is how many quotes it stands in already.
fn quoted(bytes: &[u8], mut at: usize, word: &mut Vec<u8>, depth: usize) -> usize {
    while let Some(&byte) = bytes.get(at) {
        at += 1;
        match byte {
            b'"' => break,
            // What a backslash guards in double quotes; before anything else it is itself.
            b'\\' if bytes.get(at).is_some_and(|next| b"\"\\$`".contains(next)) => {
                word.push(bytes[at]);
                at += 1;
            }
            b'\\' if bytes.get(at) == Some(&b'\n') => at += 1,
            b'$' | b'`' => {
                at = shells(bytes, at - 1, depth);
                word.push(UNKNOWN as u8);
            }
            other => word.push(other),
        }
    }
    at
}

/// Skips what the shell fills in at `at` (a `$`, or a backtick): a
/// variable, or a command run for its output with all it holds. Returns
/// where the text goes on. A `$` that is none of these is passed alone.
fn shells(bytes: &[u8], at: usize, depth: usize) -> usize {
    let after = at + 1;
    match (bytes.get(at), bytes.get(after)) {
        (Some(b'`'), _) => {
            bytes[after..].iter().position(|b| *b == b'`').map_or(bytes.len(), |close| after + close + 1)
        }
        (_, Some(b'(')) => substituted(bytes, after + 1, depth),
        (_, Some(b'{')) => {
            bytes[after..].iter().position(|b| *b == b'}').map_or(bytes.len(), |close| after + close + 1)
        }
        _ => after + bytes[after..].iter().take_while(|b| b.is_ascii_alphanumeric() || **b == b'_').count(),
    }
}

/// Skips a command run for its output, from after its `$(` to after the
/// `)` that closes it: quotes, commands within it and here-documents are
/// passed over whole, so that a bracket in what they say closes nothing.
/// Quotes that stand [`DEEPEST`] deep are not followed further: the text
/// is given up as something only the shell could read.
fn substituted(bytes: &[u8], mut at: usize, depth: usize) -> usize {
    let mut open = 1_usize;
    let mut waiting: Vec<Vec<u8>> = Vec::new();
    while let Some(&byte) = bytes.get(at) {
        at += 1;
        match byte {
            b'\\' => at += 1,
            b'\'' => at = bytes[at..].iter().position(|b| *b == b'\'').map_or(bytes.len(), |close| at + close + 1),
            b'"' if depth >= DEEPEST => return bytes.len(),
            b'"' => at = quoted(bytes, at, &mut Vec::new(), depth + 1),
            b'<' if bytes.get(at) == Some(&b'<') && bytes.get(at + 1) != Some(&b'<') => {
                let (mark, after) = here_mark(bytes, at + 1);
                waiting.push(mark);
                at = after;
            }
            b'\n' => {
                for mark in waiting.drain(..) {
                    at = here_end(bytes, at, &mark);
                }
            }
            b'(' => open += 1,
            b')' => {
                open -= 1;
                if open == 0 {
                    break;
                }
            }
            _ => {}
        }
    }
    at.min(bytes.len())
}

/// The word that ends a here-document, read from after its `<<` (a `-`
/// and quotes taken off), and where the line goes on after it.
fn here_mark(bytes: &[u8], mut at: usize) -> (Vec<u8>, usize) {
    while matches!(bytes.get(at), Some(b'-' | b' ' | b'\t')) {
        at += 1;
    }
    let mut mark = Vec::new();
    while let Some(&byte) = bytes.get(at).filter(|b| !b" \t\r\n;|&()<>".contains(b)) {
        if !b"'\"\\".contains(&byte) {
            mark.push(byte);
        }
        at += 1;
    }
    (mark, at)
}

/// Where the text goes on after the here-document that starts at the line
/// at `at` and ends with a line that is `mark`: the end, when none is.
fn here_end(bytes: &[u8], mut at: usize, mark: &[u8]) -> usize {
    while at < bytes.len() {
        let line_end = bytes[at..].iter().position(|b| *b == b'\n').map_or(bytes.len(), |end| at + end);
        let line = bytes[at..line_end].trim_ascii();
        at = (line_end + 1).min(bytes.len());
        if line == mark {
            break;
        }
    }
    at
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn ran(command: &str, output: &str) -> ToolUse {
        ToolUse {
            name: "Bash".into(),
            input: json!({ "command": command }).to_string(),
            output: Some(output.into()),
            ..ToolUse::default()
        }
    }

    /// The session's folder in these tests.
    const FOLDER: &str = "/work/rocket";

    fn read(call: &ToolUse) -> Option<PullEvent> {
        event(call, Path::new(FOLDER))
    }

    fn words(command: &str) -> Vec<Vec<String>> {
        commands(command).into_iter().map(|step| step.words).collect()
    }

    #[test]
    fn a_command_is_split_as_a_shell_would() {
        let plain = words("git push -u origin feat && gh pr create --title 'Add forks' -d | cat");
        assert_eq!(plain[1], ["gh", "pr", "create", "--title", "Add forks", "-d"]);
        assert_eq!((plain.len(), plain[2].as_slice()), (3, &["cat".to_owned()][..]));
        // What joins each command to the next is kept: it says whose failure the line's is.
        let joins = |command: &str| commands(command).into_iter().map(|step| step.then).collect::<Vec<_>>();
        assert_eq!(
            joins("a && b || c | d; e &\nf"),
            [Then::And, Then::Or, Then::Pipe, Then::Next, Then::Next, Then::Next]
        );
        // Quotes join, a backslash guards, and a line that goes on is one command.
        let joined =
            words("gh pr create \\\n  --title \"Say \\\"hi\\\" to it's\" --base=main 2>&1 > out.txt # done\necho ok");
        assert_eq!(joined[0], ["gh", "pr", "create", "--title", "Say \"hi\" to it's", "--base=main"]);
        assert_eq!(joined[1], ["echo", "ok"]);
        // What only the shell knows is one mark in its word, whatever it holds.
        let unknown = words("gh pr merge \"$PR\" --subject \"v$(cat VERSION) (final)\" `id` ${X}y");
        assert_eq!(unknown[0], ["gh", "pr", "merge", "\0", "--subject", "v\0 (final)", "\0", "\0y"]);
    }

    #[test]
    fn what_a_here_document_says_is_never_read_as_words() {
        let command = "gh pr create --title \"Fix the parser\" --body \"$(cat <<'EOF'\n## Summary\n- it's \"quoted\" :) and (odd\n- gh pr merge 9 --draft\nEOF\n)\" --draft\ngh pr view";
        let read = words(command);
        assert_eq!(read[0], ["gh", "pr", "create", "--title", "Fix the parser", "--body", "\0", "--draft"]);
        assert_eq!(read[1], ["gh", "pr", "view"]);
        // One fed to a command directly, with the dash that lets it be indented.
        let fed = words("cat <<-END > notes.md\n\tgh pr close 4\n\tEND\ngh pr close 5");
        assert_eq!(fed, [vec!["cat".to_owned()], vec!["gh".into(), "pr".into(), "close".into(), "5".into()]]);
    }

    #[test]
    fn a_pull_request_that_was_opened_is_read_from_what_gh_printed() {
        let printed = "remote: Create a pull request...\nhttps://github.com/acme/rocket/pull/128\n";
        let opened = read(&ran("git push && gh pr create --title \"Add forks\" --body 'x'", printed)).unwrap();
        assert_eq!(
            opened,
            PullEvent {
                state: PullState::Open,
                number: 128,
                repo: "acme/rocket".into(),
                title: "Add forks".into(),
                url: "https://github.com/acme/rocket/pull/128".into(),
                named: "https://github.com/acme/rocket/pull/128".into(),
                place: Place::Here,
            }
        );
        assert!(!opened.wants() && opened.ask().is_none());
        // A draft, by its short flag among others; a title the commits gave is not known here.
        let draft = read(&ran("GH_PAGER= /usr/bin/gh pr create -fd", printed)).unwrap();
        assert_eq!((draft.state, draft.title.as_str(), draft.wants()), (PullState::Draft, "", true));
        // A title only the shell knew is not shown as its name.
        assert_eq!(read(&ran("gh pr create -t \"$TITLE\" -b x", printed)).unwrap().title, "");
        // Another host's, as an own GitHub server has: its address is kept as it was printed.
        let own = read(&ran("gh pr create -f", "https://git.example.com/a/b/pull/3?x=1 ok")).unwrap();
        assert_eq!(own.url, "https://git.example.com/a/b/pull/3");
        // Its title is missing, but an address is the agent's word: `gh` is sent to GitHub's hosts only.
        assert!(own.wants() && own.ask().is_none());
        assert_eq!(draft.ask(), Some("https://github.com/acme/rocket/pull/128"));
        let cloud = read(&ran("gh pr create -f", "https://acme.ghe.com/a/b/pull/3")).unwrap();
        assert_eq!(cloud.ask(), Some("https://acme.ghe.com/a/b/pull/3"));
        assert!(!is_github("github.com.evil.example") && !is_github("ghe.com") && !is_github("evilghe.com"));
        // One that was there already was not opened by this call.
        let there =
            "a pull request for branch \"feat\" into branch \"main\" already exists:\nhttps://github.com/a/b/pull/7";
        assert_eq!(read(&ran("gh pr create -t x 2>&1 | tail -2", there)), None);
    }

    #[test]
    fn nothing_is_shown_for_a_call_that_made_nothing() {
        let printed = "https://github.com/acme/rocket/pull/128";
        // It failed, was refused, has not answered, printed no page, or only opened a browser.
        let mut failed = ran("gh pr create -t x", printed);
        failed.is_error = true;
        let mut refused = ran("gh pr create -t x", printed);
        refused.denied = true;
        let mut running = ran("gh pr create -t x", printed);
        running.output = None;
        assert_eq!((read(&failed), read(&refused), read(&running)), (None, None, None));
        assert_eq!(read(&ran("gh pr create -t x", "no commits between main and feat")), None);
        assert_eq!(read(&ran("gh pr create --web", printed)), None);
        assert_eq!(read(&ran("gh pr create --dry-run -t x", printed)), None);
        // It only looked, or it was something else that names one.
        assert_eq!(read(&ran("gh pr view 128 --json url", printed)), None);
        assert_eq!(read(&ran("echo gh pr create; open https://github.com/a/b/pull/1", printed)), None);
        assert_eq!(read(&ran("gh pr merge 128 --auto --squash", "")), None);
        // Not a pull request's page, or no page at all.
        for other in
            ["https://github.com/acme/rocket/issues/128", "http://github.com/a/b/pull/1", "https://x/a/b/pull/1"]
        {
            assert_eq!(read(&ran("gh pr create -t x", other)), None, "{other}");
        }
    }

    #[test]
    fn a_pull_request_that_was_merged_or_closed_is_the_one_the_command_named() {
        // By number: `gh` says nothing when no person runs it.
        let merged = read(&ran("gh pr merge 128 --squash --delete-branch", "")).unwrap();
        assert_eq!((merged.state, merged.number, merged.named.as_str()), (PullState::Merged, 128, "128"));
        assert!(merged.url.is_empty() && merged.wants());
        // With its repository, its page is known.
        let there = read(&ran("gh pr merge 7 -sd -R acme/rocket", "")).unwrap();
        assert_eq!((there.url.as_str(), there.repo.as_str()), ("https://github.com/acme/rocket/pull/7", "acme/rocket"));
        // By its page, by its branch, or as the branch checked out.
        let paged = read(&ran("gh pr close https://github.com/acme/rocket/pull/9 -c 'not now'", "")).unwrap();
        assert_eq!((paged.state, paged.number, paged.repo.as_str()), (PullState::Closed, 9, "acme/rocket"));
        let branch = read(&ran("gh pr merge feat/forks --merge", "")).unwrap();
        assert_eq!((branch.number, branch.named.as_str()), (0, "feat/forks"));
        let here = read(&ran("gh pr merge --squash", "")).unwrap();
        assert_eq!((here.number, here.named.as_str(), here.wants()), (0, "", true));
        // What `gh` says to a person is read where it is there.
        let told =
            read(&ran("gh pr merge -s", "✓ Squashed and merged pull request acme/rocket#128 (Add forks (again))\n"));
        let told = told.unwrap();
        assert_eq!((told.number, told.title.as_str(), told.repo.as_str()), (128, "Add forks (again)", "acme/rocket"));
        // Named by what only the shell knew: there is no telling which.
        assert_eq!(read(&ran("gh pr merge \"$PR\" --squash", "")), None);
        // The last thing a command did to one is what it left.
        let both = read(&ran("gh pr create -t 'Add forks' && gh pr merge --squash", "https://github.com/a/b/pull/2"));
        assert_eq!(both.unwrap().state, PullState::Merged);
    }

    #[test]
    fn a_merge_that_names_none_is_of_the_one_its_own_command_opened() {
        let page = "https://github.com/acme/rocket/pull/15";
        // Opened and merged in one go, as an agent does a small fix: the merge names none, since the
        // number is not known before the command runs.
        let one_go = "git commit -qam \"Fix the wait\" && git push -q -u origin fix/wait 2>/dev/null\n\
                      gh pr create --title \"Wait for the delivery\" --body \"As said.\" | head -1\n\
                      gh pr merge --squash --delete-branch 2>&1 | tail -1; git fetch -q";
        let merged = read(&ran(one_go, &format!("{page}\n"))).unwrap();
        assert_eq!(
            (merged.state, merged.number, merged.title.as_str()),
            (PullState::Merged, 15, "Wait for the delivery")
        );
        assert_eq!((merged.url.as_str(), merged.repo.as_str(), merged.named.as_str()), (page, "acme/rocket", page));
        assert!(merged.tells() && !merged.wants());
        let closed = read(&ran("gh pr create -d -t 'Try it' && gh pr close -c 'No.'", page)).unwrap();
        assert_eq!((closed.state, closed.number, closed.title.as_str()), (PullState::Closed, 15, "Try it"));
        // Another one settled in between does not take its place.
        let after = read(&ran("gh pr create -t 'Try it'; gh pr merge 12 -s; gh pr merge -s", page)).unwrap();
        assert_eq!((after.number, after.title.as_str()), (15, "Try it"));
        let other = read(&ran("gh pr create -t 'Try it'; gh pr merge 12 -s", page)).unwrap();
        assert_eq!((other.number, other.title.as_str(), other.url.as_str()), (12, "", ""));

        // Where the merge may have meant another branch's, it is not guessed at: the command went
        // elsewhere, checked out another branch, opened it in a repository it named, or hid its page.
        for apart in [
            "gh pr create -t 'Try it' && cd ../other && gh pr merge -s",
            "gh pr create -t 'Try it'; git checkout main; gh pr merge -s",
            "gh pr create -t 'Try it'; git -C . switch -q main; gh pr merge -s",
            "gh pr create -t 'Try it'; gh pr checkout 3; gh pr merge -s",
            "gh pr create -t 'Try it' -R acme/rocket; gh pr merge -s",
            "gh pr create -t 'Try it' >/dev/null; gh pr merge -s",
        ] {
            let printed = if apart.contains("/dev/null") { "" } else { page };
            let merged = read(&ran(apart, printed)).unwrap();
            assert_eq!((merged.state, merged.number, merged.title.as_str()), (PullState::Merged, 0, ""), "{apart}");
            assert!(!merged.tells(), "{apart}: a card could not say which one it was");
        }
        // Named by its branch, it says which one it is, and `gh` is asked for the rest.
        let branch = read(&ran("gh pr create -t 'Try it'; gh pr merge fix/wait -s", page)).unwrap();
        assert_eq!((branch.number, branch.branch(), branch.ask()), (0, Some("fix/wait"), Some("fix/wait")));
        assert!(branch.tells());
    }

    #[test]
    fn what_a_call_does_not_say_is_taken_from_the_conversation_or_from_gh() {
        let printed = "https://github.com/acme/rocket/pull/128";
        let block = |command: &str, output: &str| Block::Tool(ran(command, output));
        let said = [
            block("gh pr create -t 'Older'", "https://github.com/acme/rocket/pull/90"),
            block("cargo test", "ok"),
            block("gh pr create --title 'Add forks'", printed),
            Block::Text { text: "Opened it.".into() },
        ];
        let merged = |command: &str, upto: usize| {
            let mut merged = read(&ran(command, "")).unwrap();
            merged.follow(said[..upto].iter().rev(), Path::new(FOLDER));
            merged
        };
        // Merged as the branch checked out, with two the conversation opened: which one is not guessed at.
        let either = merged("gh pr merge --squash --delete-branch", 4);
        assert_eq!((either.number, either.title.as_str(), either.wants()), (0, "", true));
        // With one of the two settled since, it is the other.
        let rest = [block("gh pr create --title 'Add forks'", printed), block("gh pr close 90", "")];
        let mut here = read(&ran("gh pr merge --squash --delete-branch", "")).unwrap();
        here.follow(rest.iter().rev().chain(said[..1].iter().rev()), Path::new(FOLDER));
        assert_eq!((here.number, here.title.as_str(), here.url.as_str()), (128, "Add forks", printed));
        assert_eq!((here.state, here.named.as_str(), here.wants()), (PullState::Merged, printed, false));
        // By its number: that one's, wherever it stands in the conversation.
        let older = merged("gh pr close 90", 4);
        assert_eq!(
            (older.title.as_str(), older.repo.as_str(), older.state),
            ("Older", "acme/rocket", PullState::Closed)
        );
        // One the conversation never opened stays as the call named it, for `gh` to say.
        let other = merged("gh pr merge 7 --merge", 4);
        assert_eq!((other.number, other.title.as_str(), other.named.as_str(), other.wants()), (7, "", "7", true));
        assert_eq!(other.ask(), Some("7"), "it ran in the session's folder, where `gh` is asked");
        // What the conversation opened was settled since, by its number or as the branch checked out:
        // a merge that names none is not guessed at.
        for settling in ["gh pr merge 128 -s", "gh pr merge -s"] {
            let settled = [block("gh pr create -t 'Add forks'", printed), block(settling, "")];
            let mut again = read(&ran("gh pr merge --squash", "")).unwrap();
            again.follow(settled.iter().rev(), Path::new(FOLDER));
            assert_eq!((again.number, again.wants()), (0, true), "{settling}");
        }

        // What `gh` found fills what is missing, and never speaks of another pull request.
        let found = |number: u64, title: &str| PullRequest {
            branch: "7".into(),
            number,
            state: PullState::Merged,
            title: title.into(),
            url: format!("https://github.com/acme/rocket/pull/{number}"),
        };
        let mut other = merged("gh pr merge 7 --merge", 4);
        other.learn(&found(8, "Another"));
        assert!(other.wants(), "it was asked about 7");
        other.learn(&found(7, "Tidy the docs"));
        assert_eq!((other.title.as_str(), other.repo.as_str(), other.wants()), ("Tidy the docs", "acme/rocket", false));
        let mut titled = merged("gh pr close 90", 4);
        titled.learn(&found(90, "Renamed since"));
        assert_eq!(titled.title, "Older", "what the call said stands");
    }

    #[test]
    fn a_folder_is_followed_from_where_the_command_stood() {
        let place = |command: &str| read(&ran(command, "")).unwrap().place;
        // Once elsewhere, a folder named from there is elsewhere too.
        for command in [
            "cd ~/tools && cd api && gh pr merge 12",
            "cd /work/else && cd api && gh pr merge 12",
            "cd ../other; cd src; gh pr merge 12",
            "cd -P /work/else && gh pr merge 12",
            "cd -- /work/else && gh pr merge 12",
            "Set-Location C:\\Other; gh pr merge 12",
            "pushd /work/else && gh pr merge 12",
            "cd && gh pr merge 12",
            "cd - && gh pr merge 12",
        ] {
            assert_ne!(place(command), Place::Here, "{command}");
            assert_eq!(read(&ran(command, "")).unwrap().ask(), None, "{command}");
        }
        assert_eq!(place("cd /work/else && cd api && gh pr merge 12"), place("cd /work/else/api; gh pr merge 12"));
        // In the session's folder still.
        for command in ["cd src && cd deep && gh pr merge 12", "cd -P /work/rocket/src && gh pr merge 12"] {
            assert_eq!(place(command), Place::Here, "{command}");
        }
        // Where the engine says the command ran, and a folder named from there.
        let codex = |workdir: &str, command: &str| {
            let input = json!({ "command": ["bash", "-lc", command], "workdir": workdir }).to_string();
            read(&ToolUse { name: "shell".into(), input, output: Some(String::new()), ..ToolUse::default() })
                .unwrap()
                .place
        };
        assert_eq!(codex("/work/rocket", "cd src && gh pr merge 12"), Place::Here);
        assert_ne!(codex("/work/else", "cd src && gh pr merge 12"), Place::Here);
    }

    #[test]
    fn a_flag_is_read_with_its_value_however_it_is_written() {
        // The repository, written onto its flag: not the session's.
        for command in ["gh pr merge 5 -Racme/tools", "gh pr merge 5 -R=acme/tools", "gh pr merge -sR acme/tools 5"] {
            let merged = read(&ran(command, "")).unwrap();
            assert_eq!(
                (merged.number, merged.repo.as_str(), &merged.place),
                (5, "acme/tools", &Place::Unknown),
                "{command}"
            );
            assert_eq!(merged.url, "https://github.com/acme/tools/pull/5");
        }
        // A value's letters are no flags: a title is not a draft, nor a page in the browser.
        let page = "https://github.com/acme/rocket/pull/9";
        let opened = |command: &str| read(&ran(command, page)).map(|event| (event.state, event.title));
        assert_eq!(opened("gh pr create -tdocs-fix"), Some((PullState::Open, "docs-fix".to_owned())));
        assert_eq!(opened("gh pr create -twip -b 'dry-run of the web'"), Some((PullState::Open, "wip".to_owned())));
        assert_eq!(opened("gh pr create -t=Docs --body=-d"), Some((PullState::Open, "Docs".to_owned())));
        // Letters written together are each a flag, up to the one that takes a value.
        assert_eq!(opened("gh pr create -dft 'Add forks'"), Some((PullState::Draft, "Add forks".to_owned())));
        assert_eq!(opened("gh pr create -fd"), Some((PullState::Draft, String::new())));
        assert_eq!(opened("gh pr create -fw"), None, "opened in the browser: nothing was made yet");
    }

    #[test]
    fn a_number_means_a_pull_request_only_in_the_repository_it_was_said_in() {
        let block = |command: &str, output: &str| Block::Tool(ran(command, output));
        let follow = |command: &str, said: &[Block]| {
            let mut merged = read(&ran(command, "")).unwrap();
            merged.follow(said.iter().rev(), Path::new(FOLDER));
            merged
        };
        let here = [block("gh pr create -t 'Ours'", "https://github.com/acme/rocket/pull/7")];
        // In the session's folder, or a folder of it: the one the conversation opened there.
        for command in ["gh pr merge 7 -s", "cd /work/rocket/crates && gh pr merge 7", "cd docs; gh pr merge 7"] {
            let merged = follow(command, &here);
            assert_eq!((merged.title.as_str(), &merged.place), ("Ours", &Place::Here), "{command}");
        }
        // Moved elsewhere first, #7 is another repository's: nothing is taken, and `gh` is not
        // asked from the session's folder, where it would answer about the wrong one.
        for command in
            ["cd ../other && gh pr merge 7", "cd /work/else && gh pr merge 7", "cd \"$DIR\" && gh pr merge 7"]
        {
            let merged = follow(command, &here);
            assert_eq!((merged.title.as_str(), merged.ask()), ("", None), "{command}");
            assert_ne!(merged.place, Place::Here, "{command}");
        }
        // Told which repository: by name where it is one, and never by where the command stood.
        for command in [
            "GH_REPO=acme/tools gh pr merge 7",
            "export GH_REPO=acme/tools; gh pr merge 7",
            "gh pr merge 7 -R acme/tools",
        ] {
            let merged = follow(command, &here);
            assert_eq!((merged.title.as_str(), merged.repo.as_str()), ("", "acme/tools"), "{command}");
            assert_eq!(merged.url, "https://github.com/acme/tools/pull/7", "{command}");
        }
        let same = follow("gh pr merge 7 -R acme/rocket", &here);
        assert_eq!(same.title, "Ours", "the same repository by name");
        let unknown = follow("gh pr merge 7 -R \"$REPO\"", &here);
        assert_eq!((unknown.title.as_str(), unknown.ask(), &unknown.place), ("", None, &Place::Unknown));
        // One opened in another repository is not what a merge here meant, by number or as the branch.
        let there = [block("gh pr create -t 'Theirs' -R acme/tools", "https://github.com/acme/tools/pull/7")];
        assert_eq!(follow("gh pr merge 7", &there).title, "");
        assert_eq!(follow("gh pr merge --squash", &there).number, 0);
        // Where the engine says the command ran is where it looked.
        let mut away = ran("gh pr merge 7", "");
        away.input = json!({ "command": ["gh", "pr", "merge", "7"], "cwd": "/work/else" }).to_string();
        assert_eq!(read(&away).unwrap().place, Place::Dir("/work/else".into()));
    }

    #[test]
    fn a_merge_whose_failure_was_hidden_is_believed_only_by_what_was_printed() {
        let refused = "GraphQL: Pull Request is not mergeable (mergePullRequest)";
        // Its own failure would have failed the call: the call went well, so it did.
        assert!(read(&ran("gh pr merge 5 --squash", "")).is_some());
        assert!(read(&ran("git fetch && gh pr merge 5 --squash && git pull", "error: cannot lock ref")).is_some());
        // Behind a pipe, an `||` or another command, how it ended is lost: what it printed says.
        for hidden in ["gh pr merge 5 --squash 2>&1 | tail -3", "gh pr merge 5 || true", "gh pr close 5; git status"] {
            assert_eq!(read(&ran(hidden, refused)), None, "{hidden}");
            assert_eq!(read(&ran(hidden, "X Pull request #5 is not mergeable")), None, "{hidden}");
            assert_eq!(read(&ran(hidden, "")).map(|event| event.number), Some(5), "{hidden}");
            let told = "✓ Merged pull request acme/rocket#5 (Fix the error path)";
            assert_eq!(read(&ran(hidden, told)).map(|event| event.title), Some("Fix the error path".into()));
        }
    }

    #[test]
    fn a_merge_among_other_work_is_not_lost_to_what_that_printed() {
        // As an agent released a change: it checked, opened, merged and went back to main in one call.
        let page = "https://github.com/acme/rocket/pull/31";
        let work = "cargo test | tail -3\ngit push -q -u origin fix\ngh pr create --title \"Ask less\" --body-file pr.md\n\
                    gh pr merge --squash --delete-branch; git switch -q main; git pull -q --ff-only; gh run list -L 2";
        let printed = format!(
            "test errors_are_told ... ok\ntest result: ok. 68 passed; 0 failed; 2 ignored\n{page}\n\
             Updating 1a3c9a6..5404976\n src/lib.rs | 2 +-\nqueued Ask less (#31)\n"
        );
        for command in [work.to_owned(), format!("cd {FOLDER}; set -eo pipefail\n{work}")] {
            let merged = read(&ran(&command, &printed)).unwrap();
            assert_eq!((merged.state, merged.number, merged.title.as_str()), (PullState::Merged, 31, "Ask less"));
        }
        assert!(read(&ran("gh pr merge 5 -s; cargo test", "test result: ok. 68 passed; 0 failed;")).is_some());

        // A merge that did not happen leaves it open, as ever.
        let refused = format!("{printed}X Pull request acme/rocket#31 is not mergeable: checks failed\n");
        assert_eq!(read(&ran(work, &refused)).unwrap().state, PullState::Open);

        // `set -e` proves a merge only while it holds, and only of a command whose end it sees.
        let state = |command: &str| read(&ran(command, "GraphQL: not allowed")).map(|event| event.state);
        for proves in [
            "set -e; gh pr merge 5; true",
            "set -euo pipefail\ngh pr merge 5\ntrue",
            "set -o errexit; gh pr merge 5; ls",
        ] {
            assert_eq!(state(proves), Some(PullState::Merged), "{proves}");
        }
        for hides in [
            "set -e; gh pr merge 5 || true",
            "set -e; gh pr merge 5 | tail -1",
            "set -e; gh pr merge 5 && ls; true",
            "set -e; set +e; gh pr merge 5; true",
            "set -o pipefail; gh pr merge 5; true",
            "set -- -e; gh pr merge 5; true",
            "gh pr merge 5; set -e; true",
        ] {
            assert_eq!(state(hides), None, "{hides}");
        }
    }

    #[test]
    fn a_command_handed_to_a_shell_is_read_as_that_shell_reads_it() {
        let printed = "https://github.com/acme/rocket/pull/128";
        // As Codex hands one on: already split, the script one word.
        let mut codex = ran("", "");
        codex.input = json!({ "command": ["bash", "-lc", "git push && gh pr merge 5 --squash"] }).to_string();
        assert_eq!(read(&codex).map(|event| (event.state, event.number)), Some((PullState::Merged, 5)));
        codex.input = json!({ "command": ["gh", "pr", "close", "6"] }).to_string();
        assert_eq!(read(&codex).map(|event| event.number), Some(6));
        for wrapped in [
            "bash -lc 'gh pr create --title \"Add forks\"'",
            "/bin/sh -c \"gh pr create --title 'Add forks'\"",
            "powershell.exe -NoProfile -Command \"gh pr create --title 'Add forks'\"",
            "cmd /c gh pr create --title \"Add forks\"",
        ] {
            assert_eq!(read(&ran(wrapped, printed)).map(|event| event.title), Some("Add forks".into()), "{wrapped}");
        }
        // A shell that only runs a file, or says its version, hands on no command.
        assert_eq!(read(&ran("bash scripts/gh pr merge 5", "")), None);
        assert_eq!(read(&ran("bash --version | grep 'gh pr merge 5'", "")), None);
    }

    #[test]
    fn a_long_session_is_looked_through_only_so_far() {
        assert!(mentions(r#"{"command":"gh  pr   merge 5"}"#) && mentions(r#"{"command":["gh","pr","close","5"]}"#));
        assert!(!mentions(r#"{"content":"a high print of the proof"}"#) && !mentions(r#"{"command":"gh prmerge"}"#));
        // The one that opened it stands behind more than is read for a card.
        let mut said = vec![Block::Tool(ran("gh pr create -t 'Add forks'", "https://github.com/acme/rocket/pull/128"))];
        let filler = "x".repeat(64 * 1024);
        // What a call printed is read too, for one that may be about a pull request.
        let loud = ran("gh pr merge 3 || true", &"x".repeat(MOST));
        let mut noisy = vec![Block::Tool(ran("gh pr create -t 'Ours'", "https://github.com/acme/rocket/pull/7"))];
        noisy.extend((0..=READ / MOST).map(|_| Block::Tool(loud.clone())));
        let mut merged = read(&ran("gh pr merge 7", "")).unwrap();
        merged.follow(noisy.iter().rev(), Path::new(FOLDER));
        assert_eq!(merged.title, "", "past what is read of a session at once");
        said.extend((0..=READ / filler.len()).map(|_| Block::Tool(ran(&filler, "ok"))));
        let mut merged = read(&ran("gh pr merge 128", "")).unwrap();
        merged.follow(said.iter().rev(), Path::new(FOLDER));
        assert_eq!(merged.title, "", "not found: it lies too far back");
        merged.follow(said[..8].iter().rev(), Path::new(FOLDER));
        assert_eq!(merged.title, "Add forks");
    }

    #[test]
    fn the_github_server_of_an_agent_is_read_too() {
        let call = |name: &str, input: Value, output: Value| ToolUse {
            name: name.into(),
            input: input.to_string(),
            output: Some(output.to_string()),
            ..ToolUse::default()
        };
        let input = json!({ "owner": "acme", "repo": "rocket", "title": "Add forks", "head": "feat", "base": "main", "draft": true });
        let answer = json!({ "url": "https://api.github.com/repos/acme/rocket/pulls/128", "html_url": "https://github.com/acme/rocket/pull/128", "number": 128 });
        let opened = read(&call("mcp__github__create_pull_request", input.clone(), answer)).unwrap();
        assert_eq!((opened.state, opened.number, opened.title.as_str()), (PullState::Draft, 128, "Add forks"));
        assert_eq!(opened.url, "https://github.com/acme/rocket/pull/128");
        // One that answers with the number alone.
        let bare = read(&call("github.create_pull_request", input, json!({ "number": 5 }))).unwrap();
        assert_eq!(bare.url, "https://github.com/acme/rocket/pull/5");
        let merge = json!({ "owner": "acme", "repo": "rocket", "pullNumber": 128, "merge_method": "squash" });
        let merged = read(&call("mcp__github__merge_pull_request", merge.clone(), json!({ "merged": true }))).unwrap();
        assert_eq!((merged.state, merged.url.as_str()), (PullState::Merged, "https://github.com/acme/rocket/pull/128"));
        assert_eq!(read(&call("mcp__github__merge_pull_request", merge, json!({ "merged": false }))), None);
        // Another server's tool of the same name: believed by the page it answered with, and no
        // address on GitHub is made up for it.
        let other = json!({ "owner": "acme", "repo": "rocket", "title": "Add forks", "index": 5 });
        assert_eq!(read(&call("mcp__gitea__create_pull_request", other.clone(), json!({ "number": 5 }))), None);
        let paged = json!({ "html_url": "https://git.example.com/acme/rocket/pull/5" });
        let opened = read(&call("mcp__gitea__create_pull_request", other, paged)).unwrap();
        assert_eq!((opened.url.as_str(), opened.ask()), ("https://git.example.com/acme/rocket/pull/5", None));
        let theirs = json!({ "owner": "acme", "repo": "rocket", "pullNumber": 5 });
        assert_eq!(read(&call("mcp__gitea__merge_pull_request", theirs, json!({ "merged": true }))), None);
        // A repository that is no name makes no address.
        let odd = json!({ "owner": "../x", "repo": "y?z", "pullNumber": 1 });
        assert_eq!(read(&call("mcp__github__merge_pull_request", odd, json!({}))), None);
    }

    #[test]
    fn nesting_without_end_is_read_without_running_out_of_stack() {
        // Each `"$(` opens a quote in a command in a quote: tens of thousands of them, in a call that went well.
        let deep = format!("echo {}\n; echo gh pr merge 1", "\"$(".repeat(60_000));
        assert_eq!(read(&ran(&deep, "")), None);
        let closed = format!("gh pr merge 5 --subject {}x{}", "\"$(echo ".repeat(40), ")\"".repeat(40));
        assert_eq!(read(&ran(&closed, "")).map(|merged| merged.number), Some(5), "a few deep is still read");
    }

    #[test]
    fn many_addresses_take_no_longer_than_their_length() {
        let started = std::time::Instant::now();
        let many = "https://".repeat(MOST / 8);
        assert_eq!(read(&ran("gh pr create -t x", &many)), None);
        // One run of them that holds a pull request's address is still found.
        let run = format!("{}https://github.com/a/b/pull/4", "https://x/".repeat(2000));
        assert_eq!(read(&ran("gh pr create -t x", &run)).map(|opened| opened.number), Some(4));
        assert!(started.elapsed() < std::time::Duration::from_secs(2), "{:?}", started.elapsed());
    }

    #[test]
    fn hostile_commands_are_read_without_harm() {
        let hostile = [
            "gh pr create --title \"never closed",
            "gh pr create --title 'never closed",
            "gh pr merge $(((((",
            "gh pr merge <<",
            "gh pr merge <<EOF\nnever ended",
            "gh pr close \\",
            "gh pr create -t x `",
            "gh pr merge ${",
            "gh pr merge -R ../../etc 1",
            "gh pr merge -- -1",
            "gh pr \0\0 merge",
            "\u{feff}gh pr merge 1 > & < | ; ) ( \n\n",
        ];
        for command in hostile {
            let _ = read(&ran(command, "https://github.com/a/b/pull/1"));
            let _ = read(&ran(command, ""));
        }
        // An address is taken only as one: nothing rides along with it.
        let sneaky = read(&ran("gh pr create -t x", "https://github.com/a/b/pull/1\"><script>")).unwrap();
        assert_eq!(sneaky.url, "https://github.com/a/b/pull/1");
        assert_eq!(read(&ran("gh pr merge -R evil.example/../x/y 3", "")).unwrap().url, "");
        // Too long to be a command worth reading.
        let long = format!("gh pr merge 1 {}", "x".repeat(MOST));
        assert_eq!(read(&ran(&long, "")), None);
        assert!(is_branch("feat/forks-2") && !is_branch("--repo=x") && !is_branch("a b") && !is_branch(""));
    }
}
