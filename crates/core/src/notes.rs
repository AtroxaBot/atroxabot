//! Notes: what an agent keeps between its sessions, in `~/.atroxabot/memory/<agent>/`.
//!
//! # What is on disk
//!
//! * `notes.md` holds the agent's own notes, which are for every project: who the user is and how
//!   they like to work.
//! * `projects/<name>-<hash>.md` holds its notes on one project. A project is the folder a session
//!   works in, and for a session in a worktree the folder of the repository
//!   ([`crate::Session::project`]), so every session of the agent in that folder shares them. The name
//!   is the folder's, for whoever looks; the hash is of its whole path ([`key`]), which is what tells
//!   two projects apart. A session without a folder has no project. The path is taken as it is
//!   written and never looked up, so a folder reached through a link is another project than the
//!   folder itself.
//!
//! The agent writes both itself, with its own file tools. The app only reads them, to tell a session
//! what they hold when it starts ([`told`]), and removes them.
//!
//! # What rides along
//!
//! At most [`BUDGET`] of notes ride along with a session, which is what one file did before there
//! were two: the newest [`PROJECT`] of the project's, and of the agent's own what room that leaves.
//! Where it has a project's notes beside them, an agent is asked to keep its own under [`OWN`]. One
//! whose own are longer (they were all it had, once, so they hold every project) is told to move
//! what is about this project, and to leave what is about another for a session there: nothing is
//! thrown away to make them fit.
//!
//! # When they go
//!
//! * With the agent: all of them ([`forget`]).
//! * With the agent's last session in a project: that project's ([`forget_project`]). The shell
//!   says which session is the last, from the folder each of the sidebar's summaries carries
//!   ([`crate::SessionSummary::folder`]).
//! * Never by themselves: not at start, not for a folder that is gone, and not when a session is
//!   given another folder, so the notes on a project its only session left stay until the agent goes.
//! * Not where it cannot be known that a session is the last: while saved sessions could not be read
//!   and are not listed, and for an agent whose memory is off, whose notes wait for it to be on again.
//!
//! An API session keeps the prompt it began with, so one given another folder goes on naming the
//! notes of the project it started in.

use std::fmt::Write as _;
use std::fs;
use std::io::{ErrorKind, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::error::Result;
use crate::session::valid_id;

/// Most of an agent's notes that ride along with a session, in bytes.
const BUDGET: usize = 12_000;
/// Most of its notes on a project that do, which is also what it is asked to keep them under.
const PROJECT: usize = 8_000;
/// What it is asked to keep its own notes under where it has a project's beside them.
const OWN: usize = 4_000;
/// Most of a notes file that is read at all, from its end, in bytes.
const MAX_READ: u64 = 64_000;
/// Most of a folder's name that goes into the name of its notes, in characters.
const NAME: usize = 40;

/// What comes before the notes of an agent that works in no project.
pub const HEADING: &str = "\n\nYour notes so far:\n\n";
/// What comes before an agent's own notes where a project's follow.
pub const OWN_HEADING: &str = "\n\nYour own notes:\n\n";
/// What comes before an agent's notes on the project it works in.
pub const PROJECT_HEADING: &str = "\n\nYour notes on this project:\n\n";
/// Every heading notes may stand under in a system prompt: what follows the first of them is notes.
pub const HEADINGS: [&str; 3] = [HEADING, OWN_HEADING, PROJECT_HEADING];

/// The folder the notes of the agent `agent` are kept in. `None` for an id that could not name a
/// folder, or without a home directory.
#[must_use]
pub fn dir_of(agent: &str) -> Option<PathBuf> {
    if !valid_id(agent) {
        return None;
    }
    Config::dir().ok().map(|dir| dir.join("memory").join(agent))
}

/// The file an agent's own notes are kept in, in its notes folder `dir`.
#[must_use]
pub fn own_path(dir: &Path) -> PathBuf {
    dir.join("notes.md")
}

/// The file an agent's notes on the project in `folder` are kept in, in its notes folder `dir`.
/// `None` without a folder: there is no project then.
#[must_use]
pub fn project_path(dir: &Path, folder: &str) -> Option<PathBuf> {
    let key = key(folder);
    (!key.is_empty()).then(|| dir.join("projects").join(file_name(&key)))
}

/// What tells one project from another: the path of its folder as it was chosen, without what ends
/// it, and on Windows with `/` between its parts and in small letters, as names are read there.
/// Empty for no folder.
#[must_use]
pub fn key(folder: &str) -> String {
    key_on(folder, cfg!(windows))
}

/// [`key`] on Windows (`windows`) or elsewhere.
fn key_on(folder: &str, windows: bool) -> String {
    let folder = folder.trim();
    let written = if windows { folder.replace('\\', "/").to_lowercase() } else { folder.to_owned() };
    let cut = written.trim_end_matches('/');
    // The top of the file system is a folder too.
    if cut.is_empty() && !written.is_empty() { "/".to_owned() } else { cut.to_owned() }
}

/// The name of the file the notes on the project `key` are kept in.
fn file_name(key: &str) -> String {
    let last = key.rsplit('/').find(|part| !part.is_empty()).unwrap_or_default();
    let name: String =
        last.chars().take(NAME).map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let name = name.trim_matches('-');
    let name = if name.is_empty() { "project" } else { name };
    format!("{name}-{:016x}.md", crate::skills::fnv(key.as_bytes()))
}

/// The newest part of a notes file, and how much the file holds.
#[derive(Debug, Default, PartialEq)]
struct Notes {
    /// The file's text, or the last [`MAX_READ`] of a longer one; nothing blank at its ends.
    newest: String,
    /// How many bytes the file holds.
    size: usize,
    /// Whether the file holds more than `newest`, before it.
    longer: bool,
}

impl Notes {
    /// What `text` holds, as a file of only that.
    #[cfg(test)]
    fn of(text: &str) -> Self {
        Self { newest: text.trim().to_owned(), size: text.len(), longer: false }
    }

    /// Reads the file at `path`: nothing for one that is not there or cannot be read. A file is the
    /// agent's to write, so it may hold anything: only its end is read, and what is not text is
    /// replaced.
    fn read(path: &Path) -> Self {
        let Ok(mut file) = fs::File::open(path) else { return Self::default() };
        let Ok(size) = file.metadata().map(|data| data.len()) else { return Self::default() };
        if file.seek(SeekFrom::Start(size.saturating_sub(MAX_READ))).is_err() {
            return Self::default();
        }
        let mut bytes = Vec::new();
        if file.take(MAX_READ).read_to_end(&mut bytes).is_err() {
            return Self::default();
        }
        let text = String::from_utf8_lossy(&bytes);
        // A longer file was entered in the middle of a line: that line is left out.
        let text = match text.split_once('\n') {
            Some((_, rest)) if size > MAX_READ => rest,
            _ => text.as_ref(),
        };
        Self {
            newest: text.trim().to_owned(),
            size: usize::try_from(size).unwrap_or(usize::MAX),
            longer: size > MAX_READ,
        }
    }

    /// The newest `room` bytes of it, and whether that is less than the file holds.
    fn shown(&self, room: usize) -> (&str, bool) {
        let shown = tail(&self.newest, room);
        (shown, self.longer || shown.len() < self.newest.len())
    }

    /// Its size in kilobytes, rounded up.
    fn kb(&self) -> usize {
        self.size.div_ceil(1000)
    }
}

/// What an agent whose notes are kept in `dir` is told of them at the start of a session that works
/// in `folder` (empty for none): where they are, how to keep them, and the newest of what they hold.
#[must_use]
pub fn told(dir: &Path, folder: &str) -> String {
    let own = own_path(dir);
    match project_path(dir, folder) {
        Some(project) => told_of_both((&own, &Notes::read(&own)), (&project, &Notes::read(&project))),
        None => told_of_one(&own, &Notes::read(&own)),
    }
}

/// What an agent without a project is told of its notes in the file at `path`.
fn told_of_one(path: &Path, notes: &Notes) -> String {
    let mut told = format!(
        "\n\nYou keep notes across sessions in `{}`. Keep them short and current, under {} KB: add what will \
         matter next time (the user's preferences, decisions, where things are), and correct or remove what is no \
         longer true.",
        path.display(),
        BUDGET / 1000
    );
    let (shown, cut) = notes.shown(BUDGET);
    if cut {
        let _ = write!(
            told,
            " Your notes have grown to {} KB, so only their newest part is below: read the file when the older \
             part matters, and condense it to fit (merge, shorten, drop what no longer holds).",
            notes.kb()
        );
    }
    if !shown.is_empty() {
        let _ = write!(told, "{HEADING}{shown}");
    }
    told
}

/// What an agent is told of its own notes and of those on the project it works in, each a file and
/// what it holds.
fn told_of_both(own: (&Path, &Notes), project: (&Path, &Notes)) -> String {
    let mut told = format!(
        "\n\nYou keep notes across sessions in two files: `{}` for this project (decisions, where things are, what \
         is open), under {} KB, and `{}` for every project (the user's preferences, how they like to work), under \
         {} KB. Keep both short and current: add what will matter next time, and correct or remove what is no \
         longer true. A note about this project belongs in its file; leave one about another project where it is, \
         for a session there to move.",
        project.0.display(),
        PROJECT / 1000,
        own.0.display(),
        OWN / 1000
    );
    let (of_project, project_cut) = project.1.shown(PROJECT);
    let (of_own, own_cut) = own.1.shown(BUDGET - of_project.len());
    if own.1.size > OWN {
        let _ = write!(
            told,
            " Your own notes hold {} KB: move what is about this project into its file, and never drop what is \
             about another project to make them fit.",
            own.1.kb()
        );
        if own_cut {
            told.push_str(" Only their newest part is below: read the whole file before you change it.");
        }
    }
    if project_cut {
        let _ = write!(
            told,
            " Your notes on this project have grown to {} KB, so only their newest part is below: read the whole \
             file, then condense it to fit (merge, shorten, drop what no longer holds).",
            project.1.kb()
        );
    }
    if !of_own.is_empty() {
        let _ = write!(told, "{OWN_HEADING}{of_own}");
    }
    if !of_project.is_empty() {
        let _ = write!(told, "{PROJECT_HEADING}{of_project}");
    }
    told
}

/// The last `max` bytes of `text`, cut at a line where possible and never inside a character.
fn tail(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let start = text.ceil_char_boundary(text.len() - max);
    let rest = &text[start..];
    rest.find('\n').map_or(rest, |line| &rest[line + 1..])
}

/// Removes everything kept in the notes folder `dir`: an agent's own notes and those on every
/// project. A folder that is not there is removed already.
///
/// # Errors
/// Any other failure to remove it.
pub fn forget(dir: &Path) -> Result<()> {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Removes the notes on the project in `folder` from the notes folder `dir`, and the folder they
/// were in once it holds no other project's. Notes that are not there are removed already.
///
/// # Errors
/// Any other failure to remove the file.
pub fn forget_project(dir: &Path, folder: &str) -> Result<()> {
    let Some(path) = project_path(dir, folder) else { return Ok(()) };
    match fs::remove_file(&path) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    // Refused while another project's notes are in it, which is as it should be.
    if let Some(projects) = path.parent() {
        let _ = fs::remove_dir(projects);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty folder of its own for a test.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("atroxabot-notes-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_project_is_its_folder_however_it_is_written() {
        assert_eq!(key_on(" C:\\Dev\\App\\ ", true), "c:/dev/app");
        assert_eq!(key_on("c:/dev/app", true), key_on("C:\\Dev\\App", true));
        assert_ne!(key_on("/dev/App", false), key_on("/dev/app", false), "names differ by case elsewhere");
        assert_eq!(key_on("/dev/app//", false), "/dev/app");
        assert_eq!(key_on("/", false), "/", "the top is a folder");
        assert_eq!(key_on("  ", false), "", "no folder is no project");
        // A backslash is a letter of a name where it does not part folders.
        assert_ne!(key_on("/dev/a\\b", false), key_on("/dev/a/b", false));
    }

    #[test]
    fn a_projects_notes_are_named_after_its_folder_and_told_apart_by_its_path() {
        let dir = Path::new("/memory/scout");
        assert_eq!(project_path(dir, ""), None);
        let one = project_path(dir, "/work/My App!").unwrap();
        let other = project_path(dir, "/other/My App!").unwrap();
        let name = |path: &Path| path.file_name().unwrap().to_str().unwrap().to_owned();
        assert!(one.starts_with("/memory/scout/projects") && name(&one).starts_with("my-app-"), "{one:?}");
        assert_ne!(name(&one), name(&other), "the same name in another place is another project");
        assert_eq!(project_path(dir, "/work/My App!/").as_ref(), Some(&one), "the same folder is the same file");
        // A name with nothing to keep, and one that is very long.
        assert!(file_name("/ü").starts_with("project-"));
        let long = file_name(&format!("/{}", "a".repeat(300)));
        assert_eq!(long.len(), NAME + 1 + 16 + 3, "{long}");
        assert!(name(&one).bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.'));
    }

    #[test]
    fn an_agent_without_a_project_is_told_of_one_file() {
        let path = Path::new("/home/notes.md");
        let none = told_of_one(path, &Notes::of("  \n"));
        assert!(none.contains("`/home/notes.md`") && !none.contains(HEADING.trim()));
        let some = told_of_one(path, &Notes::of("\nLikes tabs.\n"));
        assert!(some.ends_with(&format!("{HEADING}Likes tabs.")), "{some}");
        assert!(!some.contains("have grown") && !some.contains("two files"));
        let grown = told_of_one(path, &Notes::of(&format!("old line\n{}", "x".repeat(BUDGET))));
        assert!(
            grown.contains("have grown to 13 KB") && !grown.contains("old line"),
            "only the newest part rides along"
        );
    }

    #[test]
    fn an_agent_in_a_project_is_told_of_both_files_and_shown_both() {
        let (own, project) = (Path::new("/m/notes.md"), Path::new("/m/projects/app-1.md"));
        let told = told_of_both((own, &Notes::of("Likes tabs.")), (project, &Notes::of("Tests: cargo test.")));
        let at = |text: &str| told.find(text).unwrap_or_else(|| panic!("{text} is missing in {told}"));
        assert!(at("`/m/projects/app-1.md`") < at("`/m/notes.md`"));
        assert!(at(OWN_HEADING) < at("Likes tabs.") && at("Likes tabs.") < at(PROJECT_HEADING));
        assert!(told.ends_with("Tests: cargo test."));
        assert!(!told.contains("have grown") && !told.contains("hold"), "{told}");
        // However short its own notes are, they may be from when one file held every project: it is told
        // what to do with a note about another one.
        assert!(told.contains("leave one about another project where it is"), "{told}");
        // Nothing noted yet: where to note it, and no heading over nothing.
        let empty = told_of_both((own, &Notes::default()), (project, &Notes::default()));
        assert!(empty.contains("two files") && HEADINGS.iter().all(|heading| !empty.contains(heading)));
        assert!(!told.contains("  "), "no gap where its lines are joined");
    }

    #[test]
    fn no_more_rides_along_than_one_file_did() {
        let (own, project) = (Path::new("/m/notes.md"), Path::new("/m/projects/app-1.md"));
        let lines = |word: &str, bytes: usize| {
            format!("first {word}\n{}", format!("{word}\n").repeat(bytes / (word.len() + 1)))
        };
        // Notes from when one file held every project: all of them still ride along, and the agent is told
        // to sort them, not to throw the other projects' away.
        let old = Notes::of(&lines("old", BUDGET - 100));
        let told = told_of_both((own, &old), (project, &Notes::default()));
        assert!(told.contains("first old"), "nothing of them is left out while there is room");
        assert!(
            told.contains("Your own notes hold 12 KB") && told.contains("never drop what is about another project")
        );
        assert!(!told.contains("Only their newest part"));
        // Both files full: the project's newest, and of the agent's own what room that leaves.
        let much = Notes::of(&lines("project", 3 * PROJECT));
        let told = told_of_both((own, &old), (project, &much));
        let notes = &told[told.find(OWN_HEADING).unwrap()..];
        assert!(notes.len() <= BUDGET + OWN_HEADING.len() + PROJECT_HEADING.len(), "{}", notes.len());
        assert!(!told.contains("first old") && !told.contains("first project"));
        assert!(told.contains("Only their newest part") && told.contains("on this project have grown to 25 KB"));
        let kept = notes.matches("old\n").count() * 4;
        assert!(kept > OWN - 100 && kept <= BUDGET - PROJECT + 100, "its own keep their share: {kept}");
    }

    #[test]
    fn a_notes_file_is_read_from_its_end_whatever_it_holds() {
        let dir = scratch("read");
        let path = dir.join("notes.md");
        assert_eq!(Notes::read(&path), Notes::default(), "none yet");
        fs::write(&path, b"\n caf\xc3\xa9 \xff\n").unwrap();
        let odd = Notes::read(&path);
        assert!(odd.newest.starts_with("café") && odd.size == 10, "what is not text is replaced: {odd:?}");
        // A very long one: only its end is read, from the start of a line.
        let long = format!("{}\nlast line\n", "0123456789\n".repeat(20_000));
        fs::write(&path, &long).unwrap();
        let read = Notes::read(&path);
        assert_eq!(read.size, long.len());
        assert!(read.longer && read.newest.len() < 64_000 && read.newest.starts_with("0123456789\n"));
        assert!(read.newest.ends_with("last line"));
        let (shown, cut) = read.shown(BUDGET);
        assert!(cut && shown.len() <= BUDGET && shown.ends_with("last line"));
        // A long one without a line to start at is still shown, from where it was entered.
        fs::write(&path, "x".repeat(70_000)).unwrap();
        assert_eq!(Notes::read(&path).shown(BUDGET).0.len(), BUDGET);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_a_session_is_told_is_read_from_the_agents_folder() {
        let dir = scratch("told");
        fs::write(own_path(&dir), "Likes tabs.").unwrap();
        let project = project_path(&dir, "/work/app").unwrap();
        fs::create_dir_all(project.parent().unwrap()).unwrap();
        fs::write(&project, "Tests: cargo test.").unwrap();
        let there = told(&dir, "/work/app");
        assert!(there.contains("Likes tabs.") && there.ends_with("Tests: cargo test."), "{there}");
        let elsewhere = told(&dir, "/work/other");
        assert!(elsewhere.contains("Likes tabs.") && !elsewhere.contains("cargo test"), "another project's stay there");
        let nowhere = told(&dir, "");
        assert!(nowhere.ends_with(&format!("{HEADING}Likes tabs.")) && !nowhere.contains("two files"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_projects_notes_go_alone_and_an_agents_go_together() {
        let dir = scratch("forget");
        fs::write(own_path(&dir), "Likes tabs.").unwrap();
        let (app, site) = (project_path(&dir, "/work/app").unwrap(), project_path(&dir, "/work/site").unwrap());
        fs::create_dir_all(app.parent().unwrap()).unwrap();
        fs::write(&app, "app").unwrap();
        fs::write(&site, "site").unwrap();
        forget_project(&dir, "/work/app/").unwrap();
        assert!(!app.exists() && site.exists() && own_path(&dir).exists(), "only that project's");
        forget_project(&dir, "/work/app").unwrap();
        forget_project(&dir, "").unwrap();
        assert!(site.exists() && own_path(&dir).exists(), "no folder is no project: nothing goes");
        forget_project(&dir, "/work/site").unwrap();
        assert!(!dir.join("projects").exists() && own_path(&dir).exists(), "an empty folder is not left behind");
        forget(&dir).unwrap();
        forget(&dir).unwrap();
        assert!(!dir.exists());
    }

    #[test]
    fn notes_are_only_kept_under_a_name_that_is_one() {
        assert_eq!(dir_of("../agents"), None);
        assert_eq!(dir_of(""), None);
        if let Some(dir) = dir_of("scout-1") {
            assert!(dir.ends_with(Path::new("memory").join("scout-1")));
        }
    }

    #[test]
    fn tail_cuts_at_lines_and_characters() {
        assert_eq!(tail("short", 10), "short");
        assert_eq!(tail("first line\nsecond\nthird", 12), "third");
        assert_eq!(tail("ééééé", 3), "é", "never inside a character");
    }
}
