//! What the app shows and does about a folder's git repository, through the
//! user's own `git`: the branch, what changed, a file's diff and switching
//! branch; and, through the user's own `gh`, the pull request the branch is
//! on. Every call blocks; run it off the UI thread.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::process::no_window;

mod standing;
mod web;

pub use web::Web;

/// How much of a diff is kept; the rest is cut off with a note.
const DIFF_LIMIT: usize = 200_000;
/// Most files a folder's listing holds.
const FILES_LIMIT: usize = 20_000;
/// Most folder entries looked at when a folder outside a repository is walked.
const WALK_LIMIT: usize = 200_000;

/// A folder's repository at a glance.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitStatus {
    /// The branch checked out, or a short note when detached.
    pub branch: String,
    /// Where it is on the remote (`origin/fix`), if anywhere: what it tracks, or the branch called so there.
    pub upstream: String,
    /// The remote had [`GitStatus::upstream`] and has it no more: merged or closed there.
    pub gone: bool,
    /// The repository has a remote to push to.
    pub remote: bool,
    /// Commits not pushed yet.
    pub ahead: u32,
    /// Commits not pulled yet, as far as git heard.
    pub behind: u32,
    /// When git last heard from the remote, in Unix seconds (0: never).
    pub heard: u64,
    /// What changed since the last commit.
    pub files: Vec<GitFile>,
    /// The local branches.
    pub branches: Vec<String>,
    /// The commits not pushed yet, the newest first: at most [`UNPUSHED_LIMIT`] of the
    /// [`GitStatus::ahead`] there are.
    pub unpushed: Vec<Commit>,
    /// The commits of the last day that wait no more, the newest first: pushed, or only committed where
    /// there is no remote.
    pub pushed: Vec<Commit>,
    /// Other branches with commits no remote has, and how many.
    pub elsewhere: Vec<(String, u32)>,
    /// The repository's page, where its host is known.
    pub web: Option<Web>,
}

impl GitStatus {
    /// The page of the branch, once the remote has it.
    #[must_use]
    pub fn branch_page(&self) -> Option<String> {
        let (_, name) = self.upstream.split_once('/').filter(|_| !self.gone)?;
        Some(self.web.as_ref()?.branch(name))
    }

    /// The page of `commit`, once the remote has it.
    #[must_use]
    pub fn commit_page(&self, commit: &Commit) -> Option<String> {
        let pushed = self.remote && self.pushed.iter().any(|known| known.hash == commit.hash);
        self.web.as_ref().filter(|_| pushed).map(|web| web.commit(&commit.hash))
    }
}

/// A commit, as a list of them shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Commit {
    /// Its name in full: hexadecimal digits only.
    pub hash: String,
    /// The first line of its message.
    pub subject: String,
    /// Who wrote it.
    pub author: String,
    /// When it was committed, in Unix seconds.
    pub at: u64,
    /// How many files it changed (0 for a merge, which git lists none for).
    pub files: u32,
    /// Lines added (a binary file counts none).
    pub added: u32,
    /// Lines removed.
    pub removed: u32,
}

impl Commit {
    /// The first digits of its name, as git users know it.
    #[must_use]
    pub fn short(&self) -> &str {
        self.hash.get(..7).unwrap_or(&self.hash)
    }
}

/// How many commits that wait to be pushed are read: the rest are only counted.
pub const UNPUSHED_LIMIT: usize = 50;

/// One changed file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitFile {
    /// Its path within the repository, with forward slashes.
    pub path: String,
    /// What happened to it.
    pub change: Change,
    /// Lines added (0 for a binary file, and for one git does not track yet).
    pub added: u32,
    /// Lines removed.
    pub removed: u32,
}

/// What happened to a file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Change {
    /// Its contents changed.
    #[default]
    Modified,
    /// It is new to the repository (added or not tracked yet).
    Added,
    /// It was deleted.
    Deleted,
    /// It was renamed or copied.
    Renamed,
    /// A merge left it in conflict.
    Conflict,
}

impl Change {
    /// The letter git users know it by.
    #[must_use]
    pub fn letter(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Conflict => "U",
        }
    }
}

/// Runs `git` in `folder` and returns what it printed, or what it complained about.
pub(crate) fn git(folder: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut command = Command::new("git");
    command.args(args).current_dir(folder).stdin(Stdio::null());
    // Fail rather than wait for a password nobody can type.
    command.env("GIT_TERMINAL_PROMPT", "0").env("GIT_OPTIONAL_LOCKS", "0");
    let output = no_window(&mut command).output().map_err(|e| format!("cannot run git: {e}"))?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let said = String::from_utf8_lossy(&output.stderr);
    let said = said.trim();
    Err(if said.is_empty() {
        format!("git {} failed", args.first().copied().unwrap_or_default())
    } else {
        said.to_owned()
    })
}

/// What git prints for `args` in `folder`, trimmed; `None` when it fails.
pub(crate) fn out(folder: &Path, args: &[&str]) -> Option<String> {
    git(folder, args).ok().map(|bytes| String::from_utf8_lossy(&bytes).trim().to_owned())
}

/// The repository `folder` is in, or `None` when it is in none (or git is
/// not installed).
#[must_use]
pub fn status(folder: &Path) -> Option<GitStatus> {
    // Starting git takes most of the time: what does not wait for another answer is asked beside it.
    let (mut status, counts) = std::thread::scope(|scope| {
        let counts = scope.spawn(|| git(folder, &["diff", "--numstat", "-z", "HEAD"]));
        let listing = git(folder, &["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all"]).ok()?;
        let mut status = parse_status(&String::from_utf8_lossy(&listing));
        standing::read(folder, &mut status);
        Some((status, counts.join()))
    })?;
    // Fails in a repository without a commit yet; the counts then stay 0.
    if let Ok(Ok(counts)) = counts {
        for (path, added, removed) in parse_numstat(&String::from_utf8_lossy(&counts)) {
            if let Some(file) = status.files.iter_mut().find(|file| file.path == path) {
                (file.added, file.removed) = (added, removed);
            }
        }
    }
    // A repository without a commit yet has no branch to list: the one it will start on stands in.
    if status.branches.is_empty() && !status.branch.is_empty() {
        status.branches.push(status.branch.clone());
    }
    Some(status)
}

/// Reads `git log --numstat --format=%x00%H%x1f%an%x1f%ct%x1f%s`. What is no commit is skipped:
/// the words are whoever wrote the commits'.
fn parse_commits(listing: &str) -> Vec<Commit> {
    let commit = |record: &str| {
        let mut lines = record.lines();
        let mut fields = lines.next()?.splitn(4, '\x1f');
        let hash = fields.next().filter(|hash| is_hash(hash))?.to_owned();
        let author = fields.next()?.to_owned();
        let at = fields.next()?.parse().ok()?;
        let subject = fields.next()?.trim().to_owned();
        let mut commit = Commit { hash, subject, author, at, ..Commit::default() };
        for line in lines {
            let mut counts = line.splitn(3, '\t');
            let (Some(added), Some(removed), Some(_)) = (counts.next(), counts.next(), counts.next()) else { continue };
            commit.files = commit.files.saturating_add(1);
            // A binary file's counts are "-".
            commit.added = commit.added.saturating_add(added.parse().unwrap_or(0));
            commit.removed = commit.removed.saturating_add(removed.parse().unwrap_or(0));
        }
        Some(commit)
    };
    listing.split('\0').skip(1).filter_map(commit).take(UNPUSHED_LIMIT).collect()
}

/// Whether `text` is a commit's name in full: nothing git could read as an option or a range.
fn is_hash(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// What the commit `hash` changed, as a unified diff of all its files.
///
/// # Errors
/// What git complained about, or that `hash` names no commit.
pub fn show(folder: &Path, hash: &str) -> Result<String, String> {
    if !is_hash(hash) {
        return Err(format!("\"{hash}\" is not a commit"));
    }
    // A merge is shown against its first parent: what it brought to the branch.
    let args = ["show", "--no-show-signature", "--no-color", "--format=", "--patch", "--first-parent", hash, "--"];
    git(folder, &args).map(|bytes| clipped(&bytes))
}

/// A diff git printed, cut where it gets too long to show.
fn clipped(bytes: &[u8]) -> String {
    let mut text = String::from_utf8_lossy(bytes).into_owned();
    if text.len() > DIFF_LIMIT {
        text.truncate(text.floor_char_boundary(DIFF_LIMIT));
        text.push_str("\n… the rest of this diff is too long to show");
    }
    text
}

/// Reads `git status --porcelain=v2 --branch -z`.
fn parse_status(listing: &str) -> GitStatus {
    let mut status = GitStatus::default();
    let mut records = listing.split('\0');
    while let Some(record) = records.next() {
        let (kind, rest) = record.split_once(' ').unwrap_or((record, ""));
        // The path is the last of a fixed number of fields, so it may hold spaces.
        let path = |fields: usize| rest.splitn(fields, ' ').nth(fields - 1).map(str::to_owned);
        let state = rest.split(' ').next().unwrap_or_default();
        let file = match kind {
            "#" => {
                let (key, value) = rest.split_once(' ').unwrap_or((rest, ""));
                match key {
                    "branch.head" => value.clone_into(&mut status.branch),
                    "branch.upstream" => value.clone_into(&mut status.upstream),
                    "branch.ab" => {
                        let mut counts = value.split(' ').map(|n| n.get(1..).and_then(|n| n.parse().ok()).unwrap_or(0));
                        status.ahead = counts.next().unwrap_or(0);
                        status.behind = counts.next().unwrap_or(0);
                    }
                    _ => {}
                }
                None
            }
            "1" => path(8).map(|path| {
                (
                    path,
                    if state.contains('D') {
                        Change::Deleted
                    } else if state.contains('A') {
                        Change::Added
                    } else {
                        Change::Modified
                    },
                )
            }),
            "2" => {
                // The name it had before follows as a record of its own.
                records.next();
                path(9).map(|path| (path, Change::Renamed))
            }
            "u" => path(10).map(|path| (path, Change::Conflict)),
            "?" => Some((rest.to_owned(), Change::Added)),
            _ => None,
        };
        if let Some((path, change)) = file.filter(|(path, _)| !path.is_empty()) {
            status.files.push(GitFile { path, change, ..GitFile::default() });
        }
    }
    status
}

/// Reads `git diff --numstat -z`: each file's path, lines added and removed.
fn parse_numstat(listing: &str) -> Vec<(String, u32, u32)> {
    let mut counts = Vec::new();
    let mut records = listing.split('\0');
    while let Some(record) = records.next() {
        let mut fields = record.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) = (fields.next(), fields.next(), fields.next()) else { continue };
        // A rename has no path here: the old and the new name follow.
        let path = if path.is_empty() { records.nth(1).unwrap_or_default() } else { path };
        // A binary file's counts are "-".
        counts.push((path.to_owned(), added.parse().unwrap_or(0), removed.parse().unwrap_or(0)));
    }
    counts
}

/// The changes of one file since the last commit, as a unified diff.
///
/// # Errors
/// What git complained about.
pub fn diff(folder: &Path, file: &GitFile) -> Result<String, String> {
    // Its path is from the top of the repository, which `folder` may be deep in.
    let top = out(folder, &["rev-parse", "--show-toplevel"]).map_or_else(|| folder.to_path_buf(), PathBuf::from);
    let tracked = git(&top, &["diff", "HEAD", "--", &file.path]).unwrap_or_default();
    let bytes = if tracked.is_empty() && file.change == Change::Added {
        // Not tracked yet (or no commit yet): the whole file is new. git
        // exits with 1 when the two differ, which here they always do.
        let mut command = Command::new("git");
        command.args(["diff", "--no-index", "--", "/dev/null", &file.path]).current_dir(&top).stdin(Stdio::null());
        no_window(&mut command).output().map_err(|e| format!("cannot run git: {e}"))?.stdout
    } else {
        tracked
    };
    Ok(clipped(&bytes))
}

/// Checks out the local branch `branch`.
///
/// # Errors
/// What git complained about (changes that would be overwritten).
pub fn switch(folder: &Path, branch: &str) -> Result<(), String> {
    // No branch starts with a dash; git would read it as an option.
    if branch.starts_with('-') || branch.is_empty() {
        return Err(format!("\"{branch}\" is not a branch"));
    }
    git(folder, &["checkout", branch, "--"]).map(drop)
}

/// The files under `folder`, relative to it with forward slashes, for
/// naming one in a message: what git tracks or would track (ignored files
/// left out) or, outside a repository, what a walk finds short of hidden
/// and dependency folders. At most [`FILES_LIMIT`] of them.
#[must_use]
pub fn files(folder: &Path) -> Vec<String> {
    if let Ok(listing) = git(folder, &["ls-files", "--cached", "--others", "--exclude-standard", "-z"]) {
        let listing = String::from_utf8_lossy(&listing);
        return listing.split('\0').filter(|path| !path.is_empty()).take(FILES_LIMIT).map(str::to_owned).collect();
    }
    let mut found = Vec::new();
    // ponytail: a walk that gives up after WALK_LIMIT entries and knows no ignore file; fine for a folder
    // that is not a repository, wrong for a huge one. Read `.ignore` files if that comes up.
    let mut left = WALK_LIMIT;
    let mut folders = vec![folder.to_path_buf()];
    while let Some(dir) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            left = left.saturating_sub(1);
            if left == 0 || found.len() >= FILES_LIMIT {
                found.sort();
                return found;
            }
            if name.starts_with('.') || matches!(&*name, "node_modules" | "target") {
                continue;
            }
            let path = entry.path();
            // A link is not followed, so the walk cannot go in circles.
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => folders.push(path),
                Ok(kind) if kind.is_file() => {
                    if let Ok(inside) = path.strip_prefix(folder) {
                        found.push(inside.to_string_lossy().replace('\\', "/"));
                    }
                }
                _ => {}
            }
        }
    }
    found.sort();
    found
}

/// What is right inside `folder`, for naming something in a message that
/// lies outside the session's folder: each name, a folder's with a `/` after
/// it, sorted. At most [`FILES_LIMIT`] of them; nothing when it cannot be read.
#[must_use]
pub fn entries(folder: &Path) -> Vec<String> {
    let Ok(listing) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut found: Vec<String> = listing
        .flatten()
        .take(FILES_LIMIT)
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            // A link to a folder counts as one: it is only listed, never walked.
            if entry.path().is_dir() { format!("{name}/") } else { name }
        })
        .collect();
    found.sort();
    found
}

/// The pull request a branch is on, as GitHub tells the user's own `gh`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    /// The branch it was asked for.
    pub branch: String,
    /// Its number in the repository.
    pub number: u64,
    /// Where it stands.
    pub state: PullState,
    /// Its title.
    pub title: String,
    /// Its page (always `https://` or `http://`).
    pub url: String,
}

/// Where a pull request stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullState {
    /// Open for review.
    Open,
    /// Open, but marked as a draft.
    Draft,
    /// Merged.
    Merged,
    /// Closed without merging.
    Closed,
}

/// The branch checked out in `folder` (empty when detached or in no
/// repository) and the pull request it is on, if any. Only reads: asks
/// GitHub through the user's own `gh` (which keeps its own sign-in), and
/// gives `None` without it, without a remote, or when GitHub has none.
#[must_use]
pub fn pull_request(folder: &Path) -> (String, Option<PullRequest>) {
    let branch = out(folder, &["branch", "--show-current"]).unwrap_or_default();
    // A repository nobody pushes anywhere has no pull requests: `gh` is not even started.
    let remotes = git(folder, &["remote"]).unwrap_or_default();
    if branch.is_empty() || branch.starts_with('-') || remotes.iter().all(u8::is_ascii_whitespace) {
        return (branch, None);
    }
    let pull = gh_view(folder, &branch);
    (branch, pull)
}

/// The pull request the user's own `gh` finds by `named` from `folder`: a
/// branch, a number, or a pull request's page. Only reads, as
/// [`pull_request`] does. `None` for anything that is not one of these
/// (`named` may come from a command an agent ran: it is never handed on as
/// a flag, and a page is asked about on GitHub's own hosts only: `gh` goes
/// wherever an address points), without `gh`, or when GitHub has none.
#[must_use]
pub fn pull_named(folder: &Path, named: &str) -> Option<PullRequest> {
    if asks(named) { gh_view(folder, named) } else { None }
}

/// Whether `gh` may be asked about `named`: a page on one of GitHub's hosts, a number or a branch.
fn asks(named: &str) -> bool {
    let page = named.strip_prefix("https://").is_some_and(|rest| {
        rest.split('/').next().is_some_and(crate::pull::is_github)
            && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._/".contains(&b))
    });
    page || crate::pull::is_branch(named)
}

/// Asks the user's `gh` for the pull request `named` (never something that starts with a dash).
fn gh_view(folder: &Path, named: &str) -> Option<PullRequest> {
    let mut command = Command::new("gh");
    command
        .args(["pr", "view", named, "--json", "number,state,isDraft,title,url"])
        .current_dir(folder)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        // Fail rather than ask anything, and say nothing about gh's own updates.
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GIT_TERMINAL_PROMPT", "0");
    no_window(&mut command)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| parse_pull(&String::from_utf8_lossy(&output.stdout), named))
}

/// Reads what `gh pr view --json number,state,isDraft,title,url` printed.
fn parse_pull(json: &str, branch: &str) -> Option<PullRequest> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let state = match (value["state"].as_str()?, value["isDraft"].as_bool().unwrap_or(false)) {
        ("OPEN", true) => PullState::Draft,
        ("OPEN", false) => PullState::Open,
        ("MERGED", _) => PullState::Merged,
        ("CLOSED", _) => PullState::Closed,
        _ => return None,
    };
    // The page is opened on a click: nothing but a web address is taken.
    let url = value["url"].as_str().filter(|url| url.starts_with("https://") || url.starts_with("http://"))?;
    Some(PullRequest {
        branch: branch.to_owned(),
        number: value["number"].as_u64()?,
        state,
        title: value["title"].as_str().unwrap_or_default().trim().to_owned(),
        url: url.to_owned(),
    })
}

/// Something the app asks of a folder's repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    /// Read the status again.
    Refresh,
    /// Ask the remotes what they have now, then read the status: when the user asks for it.
    Fetch,
    /// Read one file's diff.
    Diff(GitFile),
    /// Read what the commit of this name changed.
    Show(String),
    /// Check out this branch.
    Switch(String),
    /// Ask GitHub which pull request the branch checked out is on.
    Pull,
    /// Ask GitHub about the pull request a card of the conversation names
    /// ([`crate::pull::PullEvent::named`]): a branch, a number or its page.
    PullNamed(String),
}

/// What came of a [`Job`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    /// The repository as it is now, after the job.
    Status {
        /// `None` when the folder is in no repository.
        status: Option<GitStatus>,
        /// What git complained about, if the job failed.
        problem: Option<String>,
        /// The remotes were asked first ([`Job::Fetch`]).
        fetched: bool,
    },
    /// A file's diff, or a commit's.
    Diff {
        /// The file's path, or the commit's name.
        path: String,
        /// The diff, or what git complained about.
        text: Result<String, String>,
    },
    /// The pull request of the branch checked out.
    Pull {
        /// The branch it was asked for (empty when none is checked out).
        branch: String,
        /// `None` when it is on none, or GitHub could not be asked.
        pull: Option<PullRequest>,
    },
    /// The pull request a card of the conversation names.
    Named {
        /// What it was asked by.
        named: String,
        /// `None` when GitHub has none by that, or could not be asked.
        pull: Option<PullRequest>,
    },
}

/// Does `job` in `folder`: what it asked for, or the status as it is after it.
#[must_use]
pub fn run(folder: &Path, job: Job) -> Report {
    let result = match job {
        Job::Diff(file) => return Report::Diff { text: diff(folder, &file), path: file.path },
        Job::Show(hash) => return Report::Diff { text: show(folder, &hash), path: hash },
        Job::Pull => {
            let (branch, pull) = pull_request(folder);
            return Report::Pull { branch, pull };
        }
        Job::PullNamed(named) => return Report::Named { pull: pull_named(folder, &named), named },
        Job::Refresh => Ok(()),
        Job::Fetch => {
            let problem = standing::fetch(folder).err();
            return Report::Status { status: status(folder), problem, fetched: true };
        }
        Job::Switch(branch) => switch(folder, &branch),
    };
    Report::Status { status: status(folder), problem: result.err(), fetched: false }
}

/// Makes `folder` a repository on `main` for a test, with none of this computer's say in its commits; `false`
/// where there is no git, and nothing to test.
#[cfg(test)]
pub(crate) fn test_repository(folder: &Path) -> bool {
    std::fs::create_dir_all(folder).expect("temp dir");
    let made = git(folder, &["init", "--initial-branch=main"]).is_ok();
    if made {
        let config = folder.join(".git/config");
        let own = "[user]\n\tname = Test\n\temail = test@example.com\n[commit]\n\tgpgsign = false\n[maintenance]\n\tauto = false\n";
        let whole = std::fs::read_to_string(&config).expect("its configuration") + own;
        std::fs::write(config, whole).expect("write");
    }
    made
}

/// Commits everything in `folder`, for a test.
#[cfg(test)]
pub(crate) fn commit(folder: &Path, message: &str) {
    git(folder, &["add", "--all"]).expect("add");
    git(folder, &["commit", "--message", message]).expect("commit");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_listing_is_read() {
        let listing = "# branch.oid 1234\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -1\0\
            1 .M N... 100644 100644 100644 aaa bbb src/a file.rs\0\
            1 A. N... 000000 100644 100644 aaa bbb new.rs\0\
            1 .D N... 100644 100644 000000 aaa bbb gone.rs\0\
            2 R. N... 100644 100644 100644 aaa bbb R100 to.rs\0from.rs\0\
            u UU N... 100644 100644 100644 100644 aaa bbb ccc both.rs\0\
            ? notes with space.txt\0";
        let status = parse_status(listing);
        assert_eq!(
            (status.branch.as_str(), status.upstream.as_str(), status.ahead, status.behind),
            ("main", "origin/main", 2, 1)
        );
        let files: Vec<(&str, Change)> = status.files.iter().map(|f| (f.path.as_str(), f.change)).collect();
        assert_eq!(
            files,
            [
                ("src/a file.rs", Change::Modified),
                ("new.rs", Change::Added),
                ("gone.rs", Change::Deleted),
                ("to.rs", Change::Renamed),
                ("both.rs", Change::Conflict),
                ("notes with space.txt", Change::Added),
            ]
        );
        // Garbage is skipped, not trusted.
        assert_eq!(parse_status("1\0\0x y z\x002 R.\0"), GitStatus::default());
    }

    #[test]
    fn a_pull_request_is_never_asked_for_by_a_flag() {
        // What names one may come from a command an agent ran: `gh` is not started for these.
        // Nor for a page anywhere but on GitHub: `gh` would go there with what it is signed in with.
        let refused = [
            "",
            "--repo=x/y",
            "-R",
            "https://-x/a/b/pull/1",
            "https://github.com/a b",
            "a;b",
            "http://github.com/a/b/pull/1",
            "https://git.example.com/a/b/pull/1",
            "https://github.com.example.com/a/b/pull/1",
            "https://github.com@example.com/a/b/pull/1",
            "https://example.com/github.com/a/b/pull/1",
        ];
        for named in refused {
            assert!(!asks(named), "{named}");
            assert_eq!(pull_named(Path::new("/nowhere/at/all"), named), None, "{named}");
        }
        for named in
            ["128", "feature/forks", "https://github.com/acme/rocket/pull/128", "https://acme.ghe.com/a/b/pull/1"]
        {
            assert!(asks(named), "{named}");
        }
    }

    #[test]
    fn a_pull_request_is_read() {
        let pull = |json: &str| parse_pull(json, "side").map(|pull| (pull.number, pull.state));
        let json = r#"{"number":12,"state":"OPEN","isDraft":true,"title":" Faster parser ","url":"https://github.com/o/r/pull/12"}"#;
        let read = parse_pull(json, "side").expect("a pull request");
        assert_eq!(
            (read.branch.as_str(), read.title.as_str(), read.state),
            ("side", "Faster parser", PullState::Draft)
        );
        assert_eq!(pull(&json.replace("true", "false")), Some((12, PullState::Open)));
        assert_eq!(pull(&json.replace("OPEN", "MERGED")), Some((12, PullState::Merged)));
        assert_eq!(pull(&json.replace("OPEN", "CLOSED")), Some((12, PullState::Closed)));
        // Hostile or broken answers are not trusted.
        assert_eq!(pull(&json.replace("https://", "file://")), None, "only a web page is opened");
        assert_eq!(pull(&json.replace("OPEN", "LOST")), None);
        assert_eq!(pull(&json.replace("12,", "\"12\",")), None);
        assert_eq!(pull("no pull requests found"), None);
        assert_eq!(pull("[1, 2]"), None);
    }

    #[test]
    fn line_counts_are_read() {
        let counts = parse_numstat("3\t1\tsrc/a.rs\0-\t-\tpic.png\x005\t0\t\0old.rs\0new.rs\x007\t7\tlast.rs\0junk\0");
        assert_eq!(
            counts,
            [
                ("src/a.rs".to_owned(), 3, 1),
                ("pic.png".to_owned(), 0, 0),
                ("new.rs".to_owned(), 5, 0),
                ("last.rs".to_owned(), 7, 7)
            ]
        );
    }

    #[test]
    fn a_list_of_commits_is_read() {
        let (first, second) = ("a".repeat(40), "0123456789abcdef".repeat(4));
        let listing = format!(
            "\0{first}\x1fAda L\x1f1700000000\x1fAdd forks \x1f and \x01 more\n\n3\t1\tsrc/a.rs\n-\t-\tpic.png\n\
             12\t0\tsrc/{{old => new}}/b.rs\n\n\0{second}\x1fBo\x1f1700000100\x1f\n\
             \0--output=x\x1fEve\x1f1\x1fnot a commit\n1\t1\ta\n\0{first}\x1fno time\x1fsoon\x1fx\n\0"
        );
        let commits = parse_commits(&listing);
        let adds = Commit {
            hash: first.clone(),
            subject: "Add forks \x1f and \x01 more".into(),
            author: "Ada L".into(),
            at: 1_700_000_000,
            files: 3,
            added: 15,
            removed: 1,
        };
        // A merge lists no files, and a message may be empty; what is no commit is left out.
        let merge = Commit { hash: second, author: "Bo".into(), at: 1_700_000_100, ..Commit::default() };
        assert_eq!(commits, [adds, merge]);
        assert_eq!((commits[0].short(), Commit::default().short()), ("aaaaaaa", ""));
        assert!(parse_commits("").is_empty() && parse_commits("junk\0\0\x1f\x1f").is_empty());
        let many = format!("\0{first}\x1fA\x1f1\x1fs\n").repeat(UNPUSHED_LIMIT + 5);
        assert_eq!(parse_commits(&many).len(), UNPUSHED_LIMIT);
    }

    /// Against real repositories in a temporary folder; needs `git`.
    #[test]
    fn the_commits_that_wait_to_be_pushed_are_listed() {
        let dir = std::env::temp_dir().join(format!("atroxabot-push-{}", crate::new_id()));
        let (origin, work) = (dir.join("origin.git"), dir.join("work"));
        if !test_repository(&work) {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        git(&dir, &["init", "--bare", "--initial-branch=main", "origin.git"]).expect("init");
        let commit = |file: &str, text: &str, message: &str| {
            std::fs::write(work.join(file), text).expect("write");
            super::commit(&work, message);
        };
        commit("a.txt", "one\n", "first");
        // Nowhere to push to: nothing waits, however many commits there are.
        let alone = status(&work).expect("status");
        assert_eq!((alone.ahead, alone.unpushed.len()), (0, 0));

        git(&work, &["remote", "add", "origin", &origin.display().to_string()]).expect("remote");
        git(&work, &["push", "--set-upstream", "origin", "main"]).expect("push");
        assert!(status(&work).expect("status").unpushed.is_empty(), "all of it is pushed");

        commit("a.txt", "one\ntwo\nthree\n", "Add two lines");
        commit("b.txt", "new\n", "Add b\n\nWith more to say about it.");
        std::fs::write(work.join("a.txt"), "changed\n").expect("write");
        let ahead = status(&work).expect("status");
        let listed: Vec<_> = ahead.unpushed.iter().map(|c| (c.subject.as_str(), c.files, c.added, c.removed)).collect();
        assert_eq!(
            listed,
            [("Add b", 1, 1, 0), ("Add two lines", 1, 2, 0)],
            "the newest first, without what is uncommitted"
        );
        assert_eq!((ahead.ahead, ahead.unpushed[0].author.as_str()), (2, "Test"));
        assert!(ahead.unpushed.iter().all(|commit| is_hash(&commit.hash) && commit.at > 1_600_000_000));

        // What a commit changed, and only a commit's name is asked about.
        let shown = show(&work, &ahead.unpushed[1].hash).expect("show");
        assert!(
            shown.starts_with("diff --git") && shown.contains("+two") && !shown.contains("Add two lines"),
            "{shown}"
        );
        let report = run(&work, Job::Show(ahead.unpushed[0].hash.clone()));
        assert!(
            matches!(&report, Report::Diff { path, text: Ok(text) } if *path == ahead.unpushed[0].hash && text.contains("+new"))
        );
        for name in ["", "HEAD", "--output=x", "main..side", &"g".repeat(40), &"a".repeat(39)] {
            assert!(show(&work, name).is_err(), "{name}");
        }
        assert!(show(&work, &"a".repeat(40)).is_err(), "git has none by that name");

        // A branch that tracks nothing: what no remote has waits, and is counted.
        git(&work, &["checkout", "--quiet", "-b", "side"]).expect("branch");
        git(&work, &["stash", "--include-untracked"]).expect("stash");
        commit("c.txt", "c\n", "On the side");
        let side = status(&work).expect("status");
        assert_eq!((side.upstream.as_str(), side.ahead), ("", 3));
        let subjects: Vec<_> = side.unpushed.iter().map(|commit| commit.subject.as_str()).collect();
        assert_eq!(subjects, ["On the side", "Add b", "Add two lines"]);

        git(&work, &["push", "--quiet", "origin", "side"]).expect("push");
        let pushed = status(&work).expect("status");
        assert_eq!((pushed.ahead, pushed.unpushed.len()), (0, 0), "a remote has them now");
        assert_eq!(pushed.upstream, "origin/side", "and it is found there, though git was not told to track it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_outside_a_repository_is_walked() {
        let dir = std::env::temp_dir().join(format!("atroxabot-walk-{}", crate::new_id()));
        for folder in ["src/deep", ".hidden", "node_modules/x"] {
            std::fs::create_dir_all(dir.join(folder)).expect("folder");
        }
        for file in ["b.txt", "src/deep/a.rs", ".hidden/secret", "node_modules/x/index.js"] {
            std::fs::write(dir.join(file), "x").expect("write");
        }
        // Inside somebody's repository (a temp folder under one) git answers instead: nothing to check.
        if git(&dir, &["rev-parse", "--git-dir"]).is_err() {
            assert_eq!(files(&dir), ["b.txt", "src/deep/a.rs"]);
        }
        assert!(files(&dir.join("no-such-folder")).is_empty());
        // One level only, folders marked, hidden ones too (the composer leaves those out).
        assert_eq!(entries(&dir), [".hidden/", "b.txt", "node_modules/", "src/"]);
        assert!(entries(&dir.join("no-such-folder")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Against a real repository in a temporary folder; needs `git`.
    #[test]
    fn a_repository_is_read_and_switched() {
        let dir = std::env::temp_dir().join(format!("atroxabot-git-{}", crate::new_id()));
        if !test_repository(&dir) {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        assert!(status(&std::env::temp_dir().join("atroxabot-no-such-folder")).is_none());

        std::fs::write(dir.join("a.txt"), "one\ntwo\n").expect("write");
        std::fs::write(dir.join(".gitignore"), "built/\n").expect("write");
        std::fs::create_dir_all(dir.join("built")).expect("folder");
        std::fs::write(dir.join("built/out.bin"), "x").expect("write");
        assert_eq!(files(&dir), [".gitignore", "a.txt"], "what git ignores is not listed");
        std::fs::remove_file(dir.join(".gitignore")).expect("remove");
        std::fs::remove_dir_all(dir.join("built")).expect("remove");
        let before = status(&dir).expect("a repository");
        assert_eq!((before.branch.as_str(), before.branches.as_slice()), ("main", ["main".to_owned()].as_slice()));
        assert_eq!(before.files, [GitFile { path: "a.txt".into(), change: Change::Added, added: 0, removed: 0 }]);
        assert!(diff(&dir, &before.files[0]).expect("diff").contains("+two"));

        commit(&dir, "first");
        assert!(status(&dir).expect("status").files.is_empty());

        std::fs::write(dir.join("a.txt"), "one\nthree\nfour\n").expect("write");
        let changed = status(&dir).expect("status");
        assert_eq!(changed.files, [GitFile { path: "a.txt".into(), change: Change::Modified, added: 2, removed: 1 }]);
        assert!(diff(&dir, &changed.files[0]).expect("diff").contains("-two"));
        // A session may work in a folder of the repository: its files are the repository's all the same.
        let deep = dir.join("src");
        std::fs::create_dir_all(&deep).expect("folder");
        std::fs::write(deep.join("b.txt"), "new\n").expect("write");
        let seen = status(&deep).expect("status").files;
        assert_eq!(seen.iter().map(|file| file.path.as_str()).collect::<Vec<_>>(), ["a.txt", "src/b.txt"]);
        assert!(diff(&deep, &seen[0]).expect("diff").contains("-two"));
        assert!(diff(&deep, &seen[1]).expect("diff").contains("+new"));
        commit(&dir, "second");

        git(&dir, &["branch", "side"]).expect("branch");
        switch(&dir, "side").expect("switch");
        let after = status(&dir).expect("status");
        assert_eq!((after.branch.as_str(), after.branches.len()), ("side", 2));
        assert!(switch(&dir, "--orphan").is_err(), "an option is not a branch");
        let report = run(&dir, Job::Switch("main".into()));
        assert!(matches!(&report, Report::Status { status: Some(s), problem: None, .. } if s.branch == "main"));
        let refused = run(&dir, Job::Switch("no-such-branch".into()));
        assert!(matches!(&refused, Report::Status { status: Some(s), problem: Some(_), .. } if s.branch == "main"));
        // No remote: no pull request, and GitHub is not asked.
        assert_eq!(run(&dir, Job::Pull), Report::Pull { branch: "main".into(), pull: None });
        let _ = std::fs::remove_dir_all(&dir);
    }
}
