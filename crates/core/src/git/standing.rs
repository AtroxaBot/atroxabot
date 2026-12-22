//! How the work on a branch stands against its remote: what waits to be pushed, what was pushed lately, and
//! what waits on other branches.
//!
//! The rules:
//! - **A branch's place on the remote is where it is, not only what git was told.** Git knows the branch it
//!   tracks (`git push -u`). One pushed without that is found by its name; one that only tracks what it was
//!   started from (`git switch -c fix origin/main`) is not on the remote yet.
//! - **A branch the remote no longer has** was merged or closed there. What of it came to the main branch,
//!   squashed too, waits for nothing; every commit since does, and is never hidden.
//! - **What is pushed does not vanish**: it is listed for a day ([`PUSHED_FOR`]).
//! - Everything here is what git last heard. Only [`fetch`] asks the remote, when the user does.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use super::{Commit, GitStatus, UNPUSHED_LIMIT, git, out, parse_commits};
use crate::worktree::squashed;

/// How long a commit is listed after it was made, once it is pushed, as git reads it.
pub(super) const PUSHED_FOR: &str = "--since=24 hours ago";
/// How many commits back from the newest are looked at for the one a merge took in.
const LANDED_WITHIN: usize = 12;
/// How many commits of other branches are read to say how many wait on each.
const ELSEWHERE_LIMIT: usize = 500;
/// How many other branches are looked at closely.
const BRANCHES_LIMIT: usize = 12;
/// How many answers of [`landed`] are kept.
const KEPT: usize = 2_000;

/// The refs one look at a repository needs.
#[derive(Default)]
struct Refs {
    /// The local branches: their name, the full name of what they track, and whether a worktree has them.
    branches: Vec<(String, String, bool)>,
    /// The remote's branches that matter here, as `origin/main`.
    remote: HashSet<String>,
    /// What the remotes call their main branch, as `origin/main`.
    heads: Vec<String>,
}

/// Reads into `status` its branches, and how the one checked out stands against its remote.
pub(super) fn read(folder: &Path, status: &mut GitStatus) {
    let branch = status.branch.clone();
    let (remotes, refs, lately) = std::thread::scope(|scope| {
        let remotes = scope.spawn(|| remotes(folder));
        let lately = scope.spawn(|| log(folder, &[PUSHED_FOR, "HEAD"]));
        let refs = refs(folder, &branch, &status.upstream);
        (remotes.join().unwrap_or_default(), refs, lately.join().unwrap_or_default())
    });
    status.branches = refs.branches.iter().map(|(name, ..)| name.clone()).collect();
    status.remote = !remotes.is_empty();
    if !status.remote {
        // Nowhere to push to: none wait. What was committed lately is still listed.
        (status.upstream, status.ahead, status.behind) = (String::new(), 0, 0);
        status.pushed = lately;
        return;
    }
    let of = |upstream: &str| {
        // A remote's name may hold a slash: the longest that fits is it.
        let fits = remotes.iter().filter(|(name, _)| upstream.strip_prefix(name).is_some_and(|r| r.starts_with('/')));
        fits.max_by_key(|(name, _)| name.len())
    };
    let origin = remotes.iter().find(|(name, _)| name == "origin").unwrap_or(&remotes[0]);
    let main = main_branch(&refs, &origin.0);

    // Where the branch is on the remote: what it tracks, unless that is only what it was started from.
    let tracked = std::mem::take(&mut status.upstream);
    let started_from = !tracked.ends_with(&format!("/{branch}")) && main.as_deref() == Some(tracked.as_str());
    let own = of(&tracked).is_some() && !started_from;
    let namesake = || {
        let named = refs.remote.iter().filter(|name| of(name).is_some_and(|(r, _)| name[r.len() + 1..] == branch));
        named.min_by_key(|name| (!name.starts_with(&origin.0), name.len())).cloned()
    };
    if own && refs.remote.contains(&tracked) {
        status.upstream = tracked;
    } else if let Some(found) = namesake() {
        // Pushed without being told to track it, or tracking something else: git counted nothing, or the wrong thing.
        let range = format!("refs/remotes/{found}...HEAD");
        let counts = out(folder, &["rev-list", "--left-right", "--count", &range]).unwrap_or_default();
        let mut counts = counts.split_whitespace().map(|n| n.parse().unwrap_or(0));
        (status.behind, status.ahead) = (counts.next().unwrap_or(0), counts.next().unwrap_or(0));
        status.upstream = found;
    } else {
        // Tracked and not there: dropped by the remote, unless nothing was ever pushed to it.
        status.gone = own && !(refs.remote.is_empty() && refs.heads.is_empty());
        status.upstream = if own { tracked } else { String::new() };
    }

    if status.upstream.is_empty() || status.gone {
        // On no remote branch of its own: what no remote has at all waits.
        let landed = if status.gone { landed_at(folder, main.as_deref()) } else { None };
        let mut range = vec!["HEAD".to_owned(), "--not".to_owned(), "--remotes".to_owned()];
        range.extend(landed);
        let range: Vec<&str> = range.iter().map(String::as_str).collect();
        let count = out(folder, &[&["rev-list", "--count"], &range[..]].concat());
        (status.ahead, status.behind) = (count.and_then(|count| count.parse().ok()).unwrap_or(0), 0);
        if status.ahead > 0 {
            status.unpushed = log(folder, &range);
        }
    } else if status.ahead > 0 {
        status.unpushed = log(folder, &[&format!("refs/remotes/{}..HEAD", status.upstream)]);
    }

    // What was committed lately and waits no more. With more waiting than is read, it cannot be told apart.
    if status.unpushed.len() == status.ahead as usize {
        let waiting: HashSet<&str> = status.unpushed.iter().map(|commit| commit.hash.as_str()).collect();
        status.pushed = lately.into_iter().filter(|commit| !waiting.contains(commit.hash.as_str())).collect();
    }
    status.elsewhere = elsewhere(folder, &refs, &branch, main.as_deref());
    let (_, url) = of(&status.upstream).unwrap_or(origin);
    status.web = super::Web::of(url);
    status.heard = heard(folder, &status.upstream);
}

/// The newest [`UNPUSHED_LIMIT`] commits of `range`.
fn log(folder: &Path, range: &[&str]) -> Vec<Commit> {
    let limit = format!("--max-count={UNPUSHED_LIMIT}");
    // A record per commit, behind a byte no message and no path can hold; then a line per file.
    let list: [&str; 6] =
        ["log", "--no-show-signature", "--no-color", "--numstat", &limit, "--format=%x00%H%x1f%an%x1f%ct%x1f%s"];
    let listing = git(folder, &[&list, range, &["--"]].concat()).unwrap_or_default();
    parse_commits(&String::from_utf8_lossy(&listing))
}

/// The remotes: their names and the address each is fetched from.
fn remotes(folder: &Path) -> Vec<(String, String)> {
    let listing = out(folder, &["remote", "--verbose"]).unwrap_or_default();
    let remote = |line: &str| {
        let (name, address) = line.strip_suffix(" (fetch)")?.split_once('\t')?;
        Some((name.to_owned(), address.to_owned()))
    };
    // A partial clone says so behind it: `(fetch) [blob:none]`.
    listing.lines().filter_map(|line| remote(line.split(" [").next().unwrap_or(line))).collect()
}

/// The refs a look at `branch` needs, which git says tracks `upstream`.
fn refs(folder: &Path, branch: &str, upstream: &str) -> Refs {
    let mut patterns = vec!["refs/heads".to_owned()];
    patterns.extend(["HEAD", "main", "master"].map(|name| format!("refs/remotes/*/{name}")));
    if !branch.is_empty() && !branch.starts_with('(') {
        patterns.push(format!("refs/remotes/*/{branch}"));
    }
    if !upstream.is_empty() {
        patterns.push(format!("refs/remotes/{upstream}"));
    }
    let format = "--format=%(refname)%00%(upstream)%00%(symref)%00%(worktreepath)";
    let mut args = vec!["for-each-ref", format];
    args.extend(patterns.iter().map(String::as_str));
    let mut refs = Refs::default();
    for line in out(folder, &args).unwrap_or_default().lines() {
        let mut fields = line.split('\0');
        let mut field = || fields.next().unwrap_or_default();
        let (name, tracks, symbolic, worktree) = (field(), field(), field(), field());
        if let Some(name) = name.strip_prefix("refs/heads/") {
            refs.branches.push((name.to_owned(), tracks.to_owned(), !worktree.is_empty()));
        } else if let Some(name) = name.strip_prefix("refs/remotes/") {
            match symbolic.strip_prefix("refs/remotes/") {
                Some(head) => refs.heads.push(head.to_owned()),
                None => _ = refs.remote.insert(name.to_owned()),
            }
        }
    }
    refs
}

/// The main branch of `remote`: what it says that is, else the one that is called so.
fn main_branch(refs: &Refs, remote: &str) -> Option<String> {
    let of = |name: &&String| name.strip_prefix(remote).is_some_and(|rest| rest.starts_with('/'));
    let named =
        || ["main", "master"].map(|name| format!("{remote}/{name}")).into_iter().find(|n| refs.remote.contains(n));
    refs.heads.iter().find(of).cloned().or_else(named)
}

/// Whether what `tip` changed is in `target`: merged, or squashed into a commit of its own there. Kept, by the
/// commits both stand at: it takes git a handful of steps, and the answer for two commits never changes.
fn landed(folder: &Path, tip: &str, target: &str) -> bool {
    static KNOWN: Mutex<Option<HashMap<(String, String), bool>>> = Mutex::new(None);
    let key = (tip.to_owned(), target.to_owned());
    let known = || KNOWN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(known) = known().as_ref().and_then(|known| known.get(&key)).copied() {
        return known;
    }
    let landed = squashed(folder, tip, target);
    let mut known = known();
    let known = known.get_or_insert_with(HashMap::new);
    if known.len() >= KEPT {
        known.clear();
    }
    known.insert(key, landed);
    landed
}

/// The newest commit of what is checked out that a merge into `main` took in, squashed, with all before it.
fn landed_at(folder: &Path, main: Option<&str>) -> Option<String> {
    let main = out(folder, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/{}", main?)])?;
    let limit = format!("--max-count={LANDED_WITHIN}");
    let line = out(folder, &["rev-list", "--first-parent", &limit, "HEAD", "--not", "--remotes"])?;
    line.lines().find(|commit| landed(folder, commit, &main)).map(str::to_owned)
}

/// The other branches whose commits no remote has, and how many. Not those a worktree works on, which is another
/// session's to show, nor those the remote had and dropped: their fate was settled there.
fn elsewhere(folder: &Path, refs: &Refs, current: &str, main: Option<&str>) -> Vec<(String, u32)> {
    let limit = format!("--max-count={ELSEWHERE_LIMIT}");
    let list = ["log", "--no-show-signature", &limit, "--format=%S", "--branches", "--not", "--remotes", "HEAD", "--"];
    let mut waiting: Vec<(String, u32)> = Vec::new();
    for name in out(folder, &list).unwrap_or_default().lines() {
        // As short as it can be said: a tag of the same name makes it `heads/fix`.
        let name = name.strip_prefix("heads/").unwrap_or(name);
        match waiting.iter_mut().find(|(known, _)| known == name) {
            Some((_, count)) => *count += 1,
            None => waiting.push((name.to_owned(), 1)),
        }
    }
    waiting.retain(|(name, _)| {
        name != current && refs.branches.iter().any(|(branch, _, worktree)| branch == name && !worktree)
    });
    waiting.truncate(BRANCHES_LIMIT);
    let commit = |name: &str| out(folder, &["rev-parse", "--verify", "--quiet", name]);
    let main = if waiting.is_empty() { None } else { main.and_then(|main| commit(&format!("refs/remotes/{main}"))) };
    waiting.retain(|(name, _)| {
        let tracks = refs.branches.iter().find(|(branch, ..)| branch == name).map_or("", |(_, tracks, _)| tracks);
        let dropped = tracks.starts_with("refs/remotes/") && commit(tracks).is_none();
        let tip = || commit(&format!("refs/heads/{name}"));
        !dropped && !main.as_ref().is_some_and(|main| tip().is_some_and(|tip| landed(folder, &tip, main)))
    });
    waiting
}

/// When git last heard from the remote, in Unix seconds: a fetch, or a push of `upstream`. 0 when it never did.
fn heard(folder: &Path, upstream: &str) -> u64 {
    let log = format!("logs/refs/remotes/{upstream}");
    let files = out(folder, &["rev-parse", "--git-path", "FETCH_HEAD", "--git-path", &log]).unwrap_or_default();
    let changed = |file: &str| {
        let changed = std::fs::metadata(folder.join(file)).and_then(|file| file.modified()).ok()?;
        Some(changed.duration_since(UNIX_EPOCH).ok()?.as_secs())
    };
    files.lines().filter_map(changed).max().unwrap_or(0)
}

/// Has git ask the remotes what they have now. Nothing in the folder changes, and nobody is asked to sign in.
///
/// # Errors
/// What git complained about: no network, or no sign-in it can use by itself.
pub(super) fn fetch(folder: &Path) -> Result<(), String> {
    // No window to sign in with, and no waiting for a remote that stopped answering.
    let quietly = ["credential.interactive=false", "http.lowSpeedLimit=1", "http.lowSpeedTime=15"];
    let mut args: Vec<&str> = quietly.iter().flat_map(|setting| ["-c", setting]).collect();
    args.extend(["fetch", "--quiet", "--all"]);
    git(folder, &args).map(drop).map_err(|why| {
        let why = why.lines().find(|line| line.starts_with("fatal: ")).or(why.lines().next()).unwrap_or_default();
        format!("Git could not ask the remote: {}", why.trim_start_matches("fatal: "))
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::git::{status, test_repository};

    /// A repository with a remote beside it, one commit pushed; `None` without `git`.
    struct Pair {
        dir: PathBuf,
        work: PathBuf,
    }

    impl Pair {
        fn new(name: &str) -> Option<Self> {
            let dir = std::env::temp_dir().join(format!("atroxabot-{name}-{}", crate::new_id()));
            let work = dir.join("work");
            let pair = Self { dir, work };
            if !test_repository(&pair.work) {
                return None;
            }
            git(&pair.dir, &["init", "--bare", "--initial-branch=main", "origin.git"]).expect("init");
            pair.git(&["remote", "add", "origin", &pair.dir.join("origin.git").display().to_string()]);
            pair.commit("first");
            Some(pair)
        }

        fn git(&self, args: &[&str]) {
            git(&self.work, args).unwrap_or_else(|why| panic!("{args:?}: {why}"));
        }

        /// Commits a new file called after `message`.
        fn commit(&self, message: &str) {
            std::fs::write(self.work.join(format!("{message}.txt")), message).expect("write");
            crate::git::commit(&self.work, message);
        }

        /// What waits, what was pushed, and the status they are of.
        fn look(&self) -> (Vec<String>, Vec<String>, GitStatus) {
            let status = status(&self.work).expect("status");
            let said = |commits: &[Commit]| commits.iter().map(|commit| commit.subject.clone()).collect();
            (said(&status.unpushed), said(&status.pushed), status)
        }
    }

    impl Drop for Pair {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn what_is_pushed_moves_and_does_not_vanish() {
        let Some(pair) = Pair::new("pushed") else { return };
        // A remote nothing was pushed to yet: all of it waits, and nothing was dropped there.
        let (waiting, pushed, status) = pair.look();
        assert_eq!(
            (waiting, pushed.len(), status.gone, status.upstream.as_str()),
            (vec!["first".into()], 0, false, "")
        );

        pair.git(&["push", "--quiet", "--set-upstream", "origin", "main"]);
        pair.commit("second");
        let (waiting, pushed, status) = pair.look();
        assert_eq!((waiting, pushed, status.ahead), (vec!["second".into()], vec!["first".into()], 1));
        assert!(status.heard > 1_600_000_000, "a push is news from the remote too");

        pair.git(&["push", "--quiet"]);
        let (waiting, pushed, _) = pair.look();
        assert_eq!((waiting.len(), pushed), (0, vec!["second".into(), "first".into()]));

        // What was made longer ago than a day is no news.
        let old = ["-c", "user.name=T", "commit", "--quiet", "--amend", "--no-edit", "--date=2020-01-01T00:00:00Z"];
        let aged = std::process::Command::new("git")
            .args(old)
            .current_dir(&pair.work)
            .env("GIT_COMMITTER_DATE", "2020-01-01T00:00:00Z")
            .status();
        assert!(aged.is_ok_and(|aged| aged.success()));
        pair.git(&["push", "--quiet", "--force"]);
        let (waiting, pushed, _) = pair.look();
        assert_eq!((waiting.len(), pushed.contains(&"second".to_owned())), (0, false));
    }

    #[test]
    fn a_branch_is_where_it_is_on_the_remote_and_not_where_it_started() {
        let Some(pair) = Pair::new("place") else { return };
        pair.git(&["push", "--quiet", "--set-upstream", "origin", "main"]);
        // Started from the remote's main, which git then tracks: that is not where it is pushed to.
        pair.git(&["switch", "--quiet", "--create", "fix/it", "--track", "origin/main"]);
        let (waiting, _, status) = pair.look();
        assert_eq!((waiting.len(), status.upstream.as_str(), status.gone), (0, "", false));
        pair.commit("fixed");
        let (waiting, _, status) = pair.look();
        assert_eq!((waiting, status.upstream.as_str()), (vec!["fixed".into()], ""));

        // Pushed without telling git to track it, it is found there all the same.
        pair.git(&["push", "--quiet", "origin", "fix/it"]);
        let (waiting, pushed, status) = pair.look();
        assert_eq!((waiting.len(), status.upstream.as_str()), (0, "origin/fix/it"));
        assert_eq!(pushed, ["fixed", "first"]);
        pair.commit("again");
        let (waiting, _, status) = pair.look();
        assert_eq!((waiting, status.ahead, status.behind), (vec!["again".into()], 1, 0));
    }

    #[test]
    fn commits_on_a_branch_the_remote_dropped_are_never_hidden() {
        let Some(pair) = Pair::new("dropped") else { return };
        pair.git(&["push", "--quiet", "--set-upstream", "origin", "main"]);
        pair.git(&["switch", "--quiet", "--create", "side"]);
        pair.commit("one");
        pair.commit("two");
        pair.git(&["push", "--quiet", "--set-upstream", "origin", "side"]);
        // Squashed into main there, as a pull request is, and dropped.
        pair.git(&["switch", "--quiet", "main"]);
        pair.git(&["merge", "--quiet", "--squash", "side"]);
        pair.git(&["commit", "--quiet", "--message", "Side (#1)"]);
        pair.git(&["push", "--quiet", "origin", "main", ":side"]);
        assert!(status(&pair.work).expect("status").elsewhere.is_empty(), "settled there: nothing waits on it");

        pair.git(&["switch", "--quiet", "side"]);
        let (waiting, _, status) = pair.look();
        assert_eq!((waiting.len(), status.ahead, status.gone), (0, 0, true), "all of it is in main");
        assert!(status.branch_page().is_none(), "no page: the branch is not there");
        pair.commit("three");
        let (waiting, _, status) = pair.look();
        assert_eq!((waiting, status.ahead, status.gone), (vec!["three".into()], 1, true), "what came after it waits");
    }

    #[test]
    fn what_waits_on_another_branch_is_said() {
        let Some(pair) = Pair::new("elsewhere") else { return };
        pair.git(&["push", "--quiet", "--set-upstream", "origin", "main"]);
        pair.git(&["switch", "--quiet", "--create", "side"]);
        pair.commit("one");
        pair.commit("two");
        assert!(status(&pair.work).expect("status").elsewhere.is_empty(), "the one checked out shows its own");
        pair.git(&["switch", "--quiet", "main"]);
        assert_eq!(status(&pair.work).expect("status").elsewhere, [("side".to_owned(), 2)]);

        // Another session works on it in a worktree: that one shows it.
        let tree = pair.dir.join("tree").display().to_string();
        pair.git(&["worktree", "add", "--quiet", &tree, "side"]);
        assert!(status(&pair.work).expect("status").elsewhere.is_empty());
        pair.git(&["worktree", "remove", &tree]);

        // Squashed into main without ever being pushed: it is there, so nothing waits.
        pair.git(&["merge", "--quiet", "--squash", "side"]);
        pair.git(&["commit", "--quiet", "--message", "Side"]);
        pair.git(&["push", "--quiet"]);
        assert!(status(&pair.work).expect("status").elsewhere.is_empty());
    }

    #[test]
    fn the_remote_is_asked_only_by_a_fetch() {
        let Some(pair) = Pair::new("fetch") else { return };
        pair.git(&["push", "--quiet", "--set-upstream", "origin", "main"]);
        // Somebody else pushes.
        let other = pair.dir.join("other");
        git(&pair.dir, &["clone", "--quiet", "origin.git", "other"]).expect("clone");
        std::fs::write(other.join("theirs.txt"), "x").expect("write");
        git(&other, &["add", "--all"]).expect("add");
        let who = ["-c", "user.name=Bo", "-c", "user.email=bo@example.com", "-c", "commit.gpgsign=false"];
        git(&other, &[&who[..], &["commit", "--quiet", "--message", "theirs"]].concat()).expect("commit");
        git(&other, &["push", "--quiet"]).expect("push");
        assert_eq!(status(&pair.work).expect("status").behind, 0, "git has not heard of it");
        fetch(&pair.work).expect("fetch");
        assert_eq!(status(&pair.work).expect("status").behind, 1);

        pair.git(&["remote", "set-url", "origin", &pair.dir.join("nowhere.git").display().to_string()]);
        assert!(fetch(&pair.work).is_err_and(|why| why.starts_with("Git could not ask the remote: ")));
    }

    #[test]
    fn a_repository_without_a_remote_shows_what_was_committed() {
        let Some(pair) = Pair::new("alone") else { return };
        pair.git(&["remote", "remove", "origin"]);
        let (waiting, committed, status) = pair.look();
        assert_eq!((waiting.len(), committed, status.remote), (0, vec!["first".into()], false));
        assert!(status.commit_page(&status.pushed[0]).is_none());
    }
}
