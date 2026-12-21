//! The steps an agent took one after the other, folded into a line: "Read 6 files, ran 3 commands".
//!
//! A run is every tool call, and all the reasoning around them, that follow each other with no words of the
//! agent's between them, however many replies it took. Three calls or more fold: what shows is the line, and
//! under it, while the agent is at it, the one step it is on now, in one place. A click opens the line to all
//! of them. A subagent is never folded, and the card of a pull request stays under the line it was made in.
//!
//! What folds is read from the blocks as they come: a change looks again only from where the last run began,
//! so a long conversation costs nothing per event. How far a run is open is kept only of those that were
//! opened, or are on their way.

use std::collections::HashMap;

use atroxabot_core::{Block, Entry, ToolUse};

use super::thread::is_agent;
use crate::ui::{Ui, icon, id};

/// A block of the conversation: its entry, and its place in the reply.
pub(super) type At = (usize, usize);

/// From how many calls on a run is folded.
const FOLDS: usize = 3;
/// How tall the line of a run is, and the place of the step under it: as tall as a tool's row.
pub(super) const LINE: f32 = 28.0;
/// How far the steps of an opened run stand in under its line.
pub(super) const INDENT: f32 = 22.0;
/// Room under a reply, and between a run and the words after it in the same one.
pub(super) const AFTER: f32 = 10.0;
/// Most kinds of steps the line names; the rest is counted.
const KINDS: usize = 4;

/// What the line of a run says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Said {
    pub words: String,
    /// The lines its edits added and removed.
    pub sum: (u32, u32),
}

/// Steps that follow each other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Run {
    pub first: At,
    pub last: At,
    /// The last entry it reaches: past `last` where replies follow that say nothing yet.
    end: usize,
    /// How many tool calls it has.
    tools: usize,
    /// How many of them failed, and how many the user said no to.
    pub failed: usize,
    pub refused: usize,
    /// What its line says, once it was in view.
    pub said: Option<Said>,
}

impl Run {
    /// Whether it is long enough to be one line.
    fn folds(&self) -> bool {
        self.tools >= FOLDS
    }

    fn holds(&self, at: At) -> bool {
        self.first <= at && at <= self.last
    }
}

/// A run that is not simply folded.
#[derive(Debug, Clone, Copy)]
struct Turned {
    open: bool,
    /// How far its steps are open.
    share: f32,
    /// How far its line is there: a run gets one with its third call.
    line: f32,
}

/// How a block of a folding run is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Fold {
    /// How far the run's line is there, when the block is the first of the run.
    pub line: Option<f32>,
    /// How much of the block shows: 0 is nothing, and no room.
    pub shows: f32,
    /// How far it stands in.
    pub indent: f32,
    /// How much of the rail beside the steps shows.
    pub rail: f32,
    /// Whether the run ends with it.
    pub ends: bool,
}

/// What the runs were read at: how often the agent's calls changed, how many entries there were, how many
/// blocks the last of them had and whether it ended in words, and whether the agent was at work.
type Stamp = (u64, usize, usize, bool, bool);

/// The runs of a conversation.
#[derive(Default)]
pub(super) struct Steps {
    stamp: Option<Stamp>,
    /// How many entries there were when they were read.
    scanned: usize,
    runs: Vec<Run>,
    /// The agent is at work and the last run goes on.
    live: bool,
    /// The step the last run is on now.
    now: Option<At>,
    /// The step it was on when it ended, with how much of it still shows.
    leaving: Option<(At, f32)>,
    turned: HashMap<At, Turned>,
}

/// Where it is kept how far the run that begins at `first` is open.
fn share_id(first: At) -> u64 {
    id(("steps-open", first))
}

/// Where it is kept how far its line is there.
fn line_id(first: At) -> u64 {
    id(("steps-line", first))
}

impl Steps {
    /// Forgets the runs that reach into the entries from `gone` on, which went.
    pub fn forget_from(&mut self, gone: usize) {
        self.scanned = self.scanned.min(gone + 1);
        self.turned.retain(|first, _| first.0 < gone);
        (self.stamp, self.now, self.leaving) = (None, None, None);
    }

    /// The conversation is about to be drawn: reads what came since, and moves on what opens and folds.
    /// `revision` counts the changes of the agent's calls, `opened` says whether the user opened a block's
    /// detail: a run they are reading in does not fold under their eyes.
    pub fn begin(
        &mut self,
        ui: &mut Ui,
        entries: &[Entry],
        (revision, busy): (u64, bool),
        opened: impl Fn(At) -> bool,
    ) {
        let (blocks, wordy) = match entries.last() {
            Some(Entry::Reply(reply)) => {
                let said = |block: &Block| matches!(block, Block::Text { text } if !text.trim().is_empty());
                (reply.blocks.len(), reply.blocks.last().is_some_and(said))
            }
            _ => (0, false),
        };
        let stamp = (revision, entries.len(), blocks, wordy, busy);
        if self.stamp != Some(stamp) {
            let known = self.runs.last().filter(|_| self.stamp.is_some()).map(|run| (run.first, run.tools));
            let was = self.now.zip(known.map(|(first, _)| first));
            self.stamp = Some(stamp);
            self.scan(entries);
            self.follow(entries, busy);
            // The run being written has its third call: its line comes, and what stood there folds under it.
            if let Some((first, _)) = known.filter(|(_, tools)| busy && (1..FOLDS).contains(tools))
                && let Some(run) = self.runs.iter().rev().find(|run| run.first == first && run.folds())
            {
                let open = calls(entries, run.first, run.last).any(|(at, _)| opened(at));
                ui.hold(share_id(first), 1.0);
                ui.hold(line_id(first), 0.0);
                self.turned.insert(first, Turned { open, share: 1.0, line: 0.0 });
            }
            // It said something, or is done: the step it was on folds in.
            if let Some((row, first)) = was
                && !(self.live && self.runs.last().is_some_and(|run| run.first == first))
            {
                ui.hold(id(("steps-leaving", row)), 1.0);
                self.leaving = Some((row, 1.0));
            }
        }
        self.turned.retain(|first, turned| {
            turned.share = ui.spring(share_id(*first), f32::from(u8::from(turned.open)));
            turned.line = ui.spring(line_id(*first), 1.0);
            turned.open || turned.share > 0.0 || turned.line < 1.0
        });
        if let Some((row, _)) = self.leaving {
            let share = ui.spring(id(("steps-leaving", row)), 0.0);
            self.leaving = (share > 0.0).then_some((row, share));
        }
    }

    /// Reads the runs again from where the last one began, or from the entry that was last: nothing before
    /// that changes.
    fn scan(&mut self, entries: &[Entry]) {
        let tail = self.scanned.min(entries.len()).saturating_sub(1);
        let mut from = (tail, 0);
        while let Some(run) = self.runs.pop_if(|run| run.end >= tail) {
            from = run.first;
        }
        self.scanned = entries.len();
        let mut open: Option<Run> = None;
        for (index, entry) in entries.iter().enumerate().skip(from.0) {
            let Entry::Reply(reply) = entry else {
                self.runs.extend(open.take());
                continue;
            };
            let start = if index == from.0 { from.1 } else { 0 };
            for (block, held) in reply.blocks.iter().enumerate().skip(start) {
                let call = match held {
                    Block::Text { text } if text.trim().is_empty() => continue,
                    Block::Thinking { .. } => None,
                    Block::Tool(call) if !is_agent(call) => Some(call),
                    _ => {
                        self.runs.extend(open.take());
                        continue;
                    }
                };
                let at = (index, block);
                let fresh = Run { first: at, last: at, end: index, tools: 0, failed: 0, refused: 0, said: None };
                let run = open.get_or_insert(fresh);
                (run.last, run.end) = (at, index);
                if let Some(call) = call {
                    run.tools += 1;
                    run.refused += usize::from(call.denied);
                    run.failed += usize::from(call.is_error && !call.denied);
                }
            }
            if let Some(run) = &mut open {
                run.end = index;
            }
            // Why a reply failed is said under it: what comes after is another run.
            if !reply.trouble().is_empty() {
                self.runs.extend(open.take());
            }
        }
        // One that is not over by now reaches the end.
        self.live = open.is_some();
        self.runs.extend(open);
    }

    /// Finds the step the last run is on, while the agent is at work on it: a call that has not answered, or
    /// the reasoning that is being written.
    fn follow(&mut self, entries: &[Entry], busy: bool) {
        self.live &= busy && self.runs.last().is_some_and(Run::folds);
        self.now = None;
        let Some(Entry::Reply(reply)) = entries.last().filter(|_| self.live) else { return };
        let waits = |block: &Block| matches!(block, Block::Tool(call) if call.output.is_none());
        let thinks = matches!(reply.blocks.last(), Some(Block::Thinking { .. })).then(|| reply.blocks.len() - 1);
        self.now = reply.blocks.iter().rposition(waits).or(thinks).map(|block| (entries.len() - 1, block));
    }

    /// Whether the last run is folded and goes on: what the agent does next takes the place under its line.
    pub fn goes_on(&self) -> bool {
        self.live
    }

    /// The runs that reach into the entry `index`.
    fn over(&self, index: usize) -> impl Iterator<Item = &Run> {
        let start = self.runs.partition_point(|run| run.end < index);
        self.runs[start..].iter().take_while(move |run| run.first.0 <= index)
    }

    /// Whether the steps at the foot of the entry `index` go on in the next: nothing parts the two.
    pub fn joined(&self, index: usize) -> bool {
        // A reply that says nothing yet, in a run that goes on, is where its next step comes.
        let waits = |run: &Run| self.live && run.end == index && run.last.0 < index;
        self.over(index).any(|run| index < run.end || waits(run))
    }

    /// Whether the entry `index` is wholly inside a run that is folded.
    pub fn swallowed(&self, index: usize) -> bool {
        self.over(index).next().is_some_and(|run| {
            run.folds() && run.first.0 < index && index < run.end && !self.turned.contains_key(&run.first)
        })
    }

    /// What the height of the entry `index` hangs on besides what it holds: how its runs stand.
    pub fn stance(&self, index: usize) -> usize {
        let mut stance = 0usize;
        let mut take = |of: usize| stance = stance.wrapping_mul(0x0100_0193).wrapping_add(of);
        for run in self.over(index).filter(|run| run.folds() || index < run.end) {
            take(2 + usize::from(run.folds()) + usize::from(index < run.end) * 2);
            if let Some(turned) = self.turned.get(&run.first) {
                take(turned.share.to_bits() as usize);
                take(turned.line.to_bits() as usize);
            }
            if let Some((_, share)) = self.leaving.filter(|(row, _)| row.0 == index) {
                take(share.to_bits() as usize);
            }
            take(usize::from(self.now.is_some_and(|row| row.0 == index)));
        }
        stance
    }

    /// The run of the block `at`, when it is one that folds.
    pub fn run(&self, at: At) -> Option<&Run> {
        self.over(at.0).find(|run| run.holds(at)).filter(|run| run.folds())
    }

    /// How the block `at` is drawn, when it is of a run that folds.
    pub fn fold(&self, at: At) -> Option<Fold> {
        let run = self.run(at)?;
        let turned = self.turned.get(&run.first).copied().unwrap_or(Turned { open: false, share: 0.0, line: 1.0 });
        let (share, line) = (turned.share.clamp(0.0, 1.0), turned.line.clamp(0.0, 1.0));
        let stays = match self.leaving {
            _ if self.now == Some(at) => 1.0,
            Some((row, share)) if row == at => share.clamp(0.0, 1.0),
            _ => 0.0,
        };
        Some(Fold {
            line: (run.first == at).then_some(line),
            shows: share.max(stays),
            indent: INDENT * line,
            rail: share * line,
            ends: run.last == at,
        })
    }

    /// Whether the run that begins at `first` is on its way, open or folded.
    pub fn moves(&self, first: At) -> bool {
        self.turned.get(&first).is_some_and(|turned| !turned.open || turned.share < 1.0)
    }

    /// How far the run that begins at `first` is open.
    pub fn share(&self, first: At) -> f32 {
        self.turned.get(&first).map_or(0.0, |turned| turned.share.clamp(0.0, 1.0))
    }

    /// Opens the run that begins at `first`, or folds it.
    pub fn turn(&mut self, ui: &mut Ui, first: At) {
        let turned = self.turned.entry(first).or_insert_with(|| {
            ui.hold(share_id(first), 0.0);
            ui.hold(line_id(first), 1.0);
            Turned { open: false, share: 0.0, line: 1.0 }
        });
        turned.open = !turned.open;
        ui.animating = true;
    }

    /// Opens the last run, or folds it.
    #[cfg(test)]
    pub fn turn_last(&mut self, ui: &mut Ui) {
        if let Some(first) = self.runs.iter().rev().find(|run| run.folds()).map(|run| run.first) {
            self.turn(ui, first);
        }
    }

    /// The runs whose line stands in the entry `index` and has not been worded: where each begins and ends,
    /// and whether it goes on.
    pub fn unsaid(&self, index: usize) -> Vec<(At, At, bool)> {
        let last = self.runs.last().map(|run| run.first);
        self.over(index)
            .filter(|run| run.folds() && run.first.0 == index && run.said.is_none())
            .map(|run| (run.first, run.last, self.live && last == Some(run.first)))
            .collect()
    }

    /// The line of the run that begins at `first` says `said`.
    pub fn say(&mut self, first: At, said: Said) {
        if let Ok(at) = self.runs.binary_search_by_key(&first, |run| run.first) {
            self.runs[at].said = Some(said);
        }
    }
}

/// The calls of the run from `first` to `last`, with where each is.
pub(super) fn calls(entries: &[Entry], first: At, last: At) -> impl Iterator<Item = (At, &ToolUse)> {
    let replies = entries.iter().enumerate().take(last.0 + 1).skip(first.0);
    replies
        .filter_map(|(index, entry)| if let Entry::Reply(reply) = entry { Some((index, reply)) } else { None })
        .flat_map(|(index, reply)| reply.blocks.iter().enumerate().map(move |(block, held)| ((index, block), held)))
        .filter(move |(at, _)| first <= *at && *at <= last)
        .filter_map(|(at, held)| if let Block::Tool(call) = held { Some((at, call)) } else { None })
}

/// What was done, in the order it was first done, from the icons of its steps' tools: "Read 6 files, ran 3
/// commands, made an edit".
pub(super) fn told(steps: impl Iterator<Item = char>) -> String {
    let mut kinds: Vec<(char, usize)> = Vec::new();
    let mut other = 0;
    for glyph in steps {
        if let Some((_, count)) = kinds.iter_mut().find(|(kind, _)| *kind == glyph) {
            *count += 1;
        } else if thing(glyph).is_some() && kinds.len() < KINDS {
            kinds.push((glyph, 1));
        } else {
            other += 1;
        }
    }
    let mut parts: Vec<String> = kinds
        .into_iter()
        .filter_map(|(glyph, count)| thing(glyph).map(|named| (named, count)))
        .map(|((verb, one, many), count)| match count {
            1 => format!("{verb} {one}"),
            _ if many.is_empty() => format!("{verb} {one}"),
            _ => format!("{verb} {count} {many}"),
        })
        .collect();
    match (other, parts.is_empty()) {
        (0, _) => {}
        (1, true) => parts.push("used a tool".to_owned()),
        (_, true) => parts.push(format!("used {other} tools")),
        (_, false) => parts.push(format!("{other} more")),
    }
    let mut words = parts.join(", ");
    if let Some(first) = words.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    words
}

/// How a kind of step is told: what was done, to one, and to several (nothing where it is always one).
fn thing(glyph: char) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match glyph {
        icon::TERMINAL => ("ran", "a command", "commands"),
        icon::FILE => ("read", "a file", "files"),
        icon::PEN => ("made", "an edit", "edits"),
        icon::SEARCH => ("did", "a search", "searches"),
        icon::GLOBE => ("looked at", "a page", "pages"),
        icon::LIST => ("updated", "its tasks", ""),
        icon::SPARKLES => ("used", "a skill", "skills"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use atroxabot_core::Reply;

    use super::*;

    /// A reply of `kinds`: `t`ext, a `b`lank, `r`easoning, a `c`all that answered, one that `w`aits, one that
    /// failed (`x`), one that was refused (`n`), and a subagent (`a`).
    fn reply(kinds: &str) -> Entry {
        let call = |name: &str, output: Option<&str>| ToolUse {
            name: name.into(),
            output: output.map(str::to_owned),
            ..ToolUse::default()
        };
        let blocks = kinds.chars().map(|kind| match kind {
            't' => Block::Text { text: "Words.".into() },
            'b' => Block::Text { text: "\n ".into() },
            'r' => Block::Thinking { text: "Hm.".into() },
            'w' => Block::Tool(call("Bash", None)),
            'x' => Block::Tool(ToolUse { is_error: true, ..call("Bash", Some("no")) }),
            'n' => Block::Tool(ToolUse { is_error: true, denied: true, ..call("Bash", Some("no")) }),
            'a' => Block::Tool(call("Task", Some("done"))),
            _ => Block::Tool(call("Read", Some("ok"))),
        });
        Entry::Reply(Arc::new(Reply { blocks: blocks.collect(), ..Reply::default() }))
    }

    fn user() -> Entry {
        Entry::Note { text: "between".into() }
    }

    /// The runs of `entries`, as a session that is opened has them.
    fn runs(entries: &[Entry]) -> Vec<Run> {
        let mut steps = Steps::default();
        steps.scan(entries);
        steps.runs
    }

    /// Draws `frames` frames of `entries` with the agent at work or not (`busy`).
    fn frames(steps: &mut Steps, ui: &mut Ui, entries: &[Entry], busy: bool, frames: usize) {
        let revision = entries.iter().map(|entry| format!("{entry:?}").len() as u64).sum();
        for _ in 0..frames {
            ui.begin(0.016, 1.0);
            steps.begin(ui, entries, (revision, busy), |_| false);
            ui.end();
        }
    }

    #[test]
    fn steps_that_follow_each_other_are_one_run_over_replies() {
        let entries = [user(), reply("rc"), reply("bcx"), reply("n"), reply("rt"), reply("cat"), reply("ccc"), user()];
        let found = runs(&entries);
        let spans: Vec<_> = found.iter().map(|run| (run.first, run.last, run.tools)).collect();
        // The words, the subagent and the user's message each end one.
        assert_eq!(spans, [((1, 0), (4, 0), 4), ((5, 0), (5, 0), 1), ((6, 0), (6, 2), 3)]);
        assert_eq!((found[0].failed, found[0].refused), (1, 1), "one the user said no to did not fail");
        let steps = Steps { runs: found, ..Steps::default() };
        assert!(steps.joined(1) && steps.joined(3) && !steps.joined(4) && !steps.joined(6));
        assert!(steps.swallowed(2) && !steps.swallowed(1) && !steps.swallowed(4), "its first and last hold more");
        assert!(steps.fold((5, 0)).is_none(), "one call is its own row");
        let first = steps.fold((1, 0)).expect("it folds");
        assert_eq!((first.line, first.shows, first.ends), (Some(1.0), 0.0, false));
        assert!(steps.fold((4, 0)).is_some_and(|fold| fold.ends && fold.line.is_none()));
        assert!(steps.fold((4, 1)).is_none(), "the words are no step");
        // Why a reply broke off is said under it: the next one is another run.
        let mut broken = [reply("ccc"), reply("ccc")];
        if let Entry::Reply(reply) = &mut broken[0] {
            Arc::make_mut(reply).problem = "The connection was lost.".into();
        }
        assert_eq!(runs(&broken).len(), 2);
    }

    #[test]
    fn what_comes_in_is_read_as_if_it_had_always_been_there() {
        // Every reply grows by a block at a time, as a session is written.
        let whole = ["r", "cr", "c", "", "bcrcc", "tcc", "c", "a", "rcccc", "ct", "tcccccc", "b", "xnc"];
        let mut entries: Vec<Entry> = Vec::new();
        let mut steps = Steps::default();
        for (index, kinds) in whole.iter().enumerate() {
            if index % 5 == 4 {
                entries.push(user());
            }
            entries.push(reply(""));
            for end in 0..=kinds.len() {
                *entries.last_mut().expect("one was pushed") = reply(&kinds[..end]);
                steps.scan(&entries);
                assert_eq!(steps.runs, runs(&entries), "{index}, {end}");
            }
        }
        // One that is taken back leaves what was there before it.
        entries.pop();
        steps.forget_from(entries.len());
        steps.scan(&entries);
        assert_eq!(steps.runs, runs(&entries));
        steps.scan(&[]);
        assert!(steps.runs.is_empty());
    }

    #[test]
    fn a_run_folds_with_its_third_call_and_shows_the_step_it_is_on() {
        let (mut steps, mut ui) = (Steps::default(), Ui::default());
        let mut entries = vec![user(), reply("c"), reply("w")];
        frames(&mut steps, &mut ui, &entries, true, 1);
        assert!(steps.fold((1, 0)).is_none() && !steps.goes_on(), "two calls are two rows");
        // The third comes: the line grows over the first two, which fold under it.
        entries[2] = reply("c");
        entries.push(reply("w"));
        frames(&mut steps, &mut ui, &entries, true, 1);
        let first = steps.fold((1, 0)).expect("a run now");
        assert!(first.shows > 0.5 && first.line.is_some_and(|line| line < 0.5), "it only began to: {first:?}");
        frames(&mut steps, &mut ui, &entries, true, 60);
        assert_eq!(steps.fold((1, 0)).map(|fold| (fold.shows, fold.line)), Some((0.0, Some(1.0))));
        assert_eq!(steps.fold((3, 0)).map(|fold| fold.shows), Some(1.0), "what it is on shows");
        assert!(steps.turned.is_empty() && steps.goes_on(), "nothing is kept of a run that is folded");
        // It answers, and the next reply has not said anything: the place under the line waits for it.
        entries[3] = reply("c");
        entries.push(reply(""));
        frames(&mut steps, &mut ui, &entries, true, 1);
        assert!(steps.goes_on() && steps.joined(3) && steps.joined(4) && steps.now.is_none());
        // Reasoning is a step too; words end the run, and the step it was on folds in.
        entries[4] = reply("r");
        frames(&mut steps, &mut ui, &entries, true, 1);
        assert_eq!(steps.fold((4, 0)).map(|fold| fold.shows), Some(1.0));
        entries[4] = reply("rt");
        frames(&mut steps, &mut ui, &entries, true, 1);
        assert!(!steps.goes_on());
        let leaving = steps.fold((4, 0)).map_or(0.0, |fold| fold.shows);
        assert!(leaving > 0.5 && leaving < 1.0, "{leaving}");
        frames(&mut steps, &mut ui, &entries, true, 60);
        assert_eq!(steps.fold((4, 0)).map(|fold| fold.shows), Some(0.0));
    }

    #[test]
    fn a_run_opens_and_folds_on_a_spring() {
        let (mut steps, mut ui) = (Steps::default(), Ui::default());
        let entries = [reply("cccc"), reply("t")];
        frames(&mut steps, &mut ui, &entries, false, 1);
        let folded = steps.stance(0);
        steps.turn(&mut ui, (0, 0));
        frames(&mut steps, &mut ui, &entries, false, 1);
        let share = steps.share((0, 0));
        assert!(share > 0.0 && share < 1.0 && steps.stance(0) != folded, "on its way, and measured again: {share}");
        frames(&mut steps, &mut ui, &entries, false, 60);
        assert_eq!(steps.fold((0, 2)).map(|fold| fold.shows), Some(1.0));
        steps.turn(&mut ui, (0, 0));
        frames(&mut steps, &mut ui, &entries, false, 60);
        assert!(steps.turned.is_empty() && steps.stance(0) == folded);
        assert_eq!(steps.stance(1), 0, "an entry with no steps has nothing to do with it");
    }

    #[test]
    fn a_run_that_is_read_in_does_not_fold_under_the_eyes() {
        let (mut steps, mut ui) = (Steps::default(), Ui::default());
        let mut begin = |entries: &[Entry]| {
            ui.begin(0.016, 1.0);
            steps.begin(&mut ui, entries, (entries.len() as u64, true), |at| at == (0, 0));
            ui.end();
        };
        begin(&[reply("cc")]);
        for _ in 0..60 {
            begin(&[reply("cc"), reply("w")]);
        }
        assert_eq!(steps.fold((0, 1)).map(|fold| fold.shows), Some(1.0));
    }

    #[test]
    fn the_line_says_what_was_done() {
        let said = |glyphs: &[char]| told(glyphs.iter().copied());
        let some = [icon::FILE, icon::TERMINAL, icon::FILE, icon::PEN];
        assert_eq!(said(&some), "Read 2 files, ran a command, made an edit");
        assert_eq!(said(&[icon::LIST, icon::LIST, icon::WRENCH]), "Updated its tasks, 1 more");
        assert_eq!(said(&[icon::WRENCH, icon::WRENCH, icon::BOT]), "Used 3 tools");
        let all = [icon::FILE, icon::TERMINAL, icon::PEN, icon::SEARCH, icon::GLOBE, icon::GLOBE, icon::SEARCH];
        assert_eq!(said(&all), "Read a file, ran a command, made an edit, did 2 searches, 2 more");
        assert_eq!(said(&[]), "");
    }
}
