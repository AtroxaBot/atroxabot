//! An open session and how its conversation is drawn: the user's messages
//! as bubbles (with what they sent along), the agent's answer as Markdown,
//! its reasoning folded away, and every tool call as a row that opens to
//! show what went in and out. A subagent is a card in the conversation and
//! a row in the side panel's list: either opens what it said and did, which
//! reads like a conversation of its own under a bar that leads back.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use atroxabot_core::attach::media_type;
use atroxabot_core::git::{PullRequest, PullState};
use atroxabot_core::lead::{self, Work};
use atroxabot_core::pull::{self, PullEvent};
use atroxabot_core::skills::Loaded;
use atroxabot_core::stats::{Calls, Ledger, Tally};
use atroxabot_core::{
    AgentEvent, Ask, Block, Entry, Lead, Reply, Sender, Session, SessionSummary, Todo, TodoState, ToolUse, tools,
};
use serde_json::Value;
use winit::window::CursorIcon;

use super::change;
use super::find::Find;
use super::lead::{Desk, Worker};
use super::lead_page::{MarkOf, Told};
use super::limits::Resume;
use super::menu::folder_name;
use super::queue::{Back, Waiting};
use super::steps::{self, Fold, Said, Steps};
use super::widgets::Scroll;
use crate::app::Action;
use crate::doc::{Doc, DocPos, INK_MUTED, INK_TEXT};
use crate::image::Lookup;
use crate::paint::{Color, Painter, Rect, fade, mix};
use crate::text::{Style, TextLayout};
use crate::theme;
use crate::tip::{self, Tip};
use crate::ui::{DRAG_SCROLL, Ui, icon, id, past};

/// Where a fork takes a conversation up to: the entry whose fork button was clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    /// With the reply at this entry: the fork goes on from what the agent said there.
    After(usize),
    /// Before the user's message at this entry, which the fork has them write again.
    Before(usize),
}

/// What the conversation is drawn with that is not its own.
#[derive(Clone, Copy)]
pub(super) struct Around<'a> {
    /// The colour the agent wears.
    pub color: Color,
    /// How another session stands, by its id: for what a lead's conversation says of it.
    pub worker: &'a dyn Fn(&str) -> Option<Worker>,
    /// Draws the mark of a provider: what that session runs on.
    pub mark: MarkOf<'a>,
}

/// What a call of a lead's is about, read once from it, after the lengths of the input and the answer it
/// was read from.
type WorkCard = ((usize, Option<usize>), Rc<Work>);

/// A file a run of replies changed: its path, the lines added to it and the lines removed from it.
type FileCount = (String, u32, u32);
/// The files a run of replies changed, after the weight of the calls they were gathered from.
type Gathered = (usize, Vec<FileCount>);

/// What a tool call's row shows, worked out once from its input rather than at every frame.
#[derive(Default)]
pub(super) struct Row {
    /// The length of the input it was worked out from; `None` before it was.
    of: Option<usize>,
    /// The icon of its kind of tool.
    pub icon: char,
    /// What it was called on, in a line.
    pub about: String,
    /// The session a call of the lead's is on, by its id: its title goes before that.
    pub session: String,
    /// The lines it added to a file and removed from it, when it is one that changes a file.
    pub changed: Option<(u32, u32)>,
}

/// Where the pieces being drawn stand: the first half of their layout keys, and the entries of
/// the conversation before the reply they are of, which a subagent's pieces have none of.
type Base<'a> = (usize, Option<&'a [Entry]>);

/// What a tool call did to a pull request, read once from the call rather than at every frame.
struct PullCard {
    /// The lengths of the call's input and answer it was read from.
    of: (usize, usize),
    /// What its card shows; `None` for a call that did nothing to one, as nearly all are.
    event: Option<Rc<PullEvent>>,
}

/// A subagent's kind and what it was started for, read once from its call's input.
struct Brief {
    /// The length of the input they were read from.
    of: usize,
    kind: String,
    description: String,
}

impl Brief {
    /// What the subagent is listed as: what it was started for, or else its kind.
    fn label(&self) -> &str {
        if self.description.is_empty() { &self.kind } else { &self.description }
    }
}

/// Something worked out from a session's messages, after the count of their changes and the number
/// of entries it was worked out at.
type Summed<T> = Option<((u64, usize), T)>;

/// What is known of an entry of the conversation from when it was last drawn: enough to leave it
/// alone while it is out of view.
#[derive(Default)]
struct Seen {
    /// How tall it was; `None` before it was ever drawn.
    height: Option<f32>,
    /// The width and scale it was laid out at.
    fits: (u32, u32),
    /// How much it held and how it stood ([`weight`]): another now, and it is measured again.
    weight: usize,
    /// The blocks of it text can be marked in, in the order they are drawn.
    marks: Vec<(usize, usize)>,
}

/// What the user just opened or folded: it is kept in view while it moves.
#[derive(Clone, Copy)]
struct Turned {
    key: (usize, usize),
    /// Whether it is the line of a run of steps, and not the block at `key` itself.
    line: bool,
    /// Where it begins and ends on screen, and in how many frames it was drawn since.
    top: f32,
    bottom: f32,
    frames: u8,
}

/// How much `entry` holds, with whether it is being written (`live`) and whether it ends a run of
/// replies (`ends`): what its height hangs on besides the width, for an entry that is not the newest.
fn weight(entry: &Entry, live: bool, ends: bool) -> usize {
    let held = match entry {
        Entry::User { text, files, .. } => text.len() + files.len(),
        Entry::Reply(reply) => reply.blocks.len(),
        Entry::Summary { text } | Entry::Note { text } => text.len(),
    };
    held * 4 + usize::from(live) * 2 + usize::from(ends)
}

/// The words of `block`, when it is one of the answer's.
fn words(block: &Block) -> Option<&str> {
    if let Block::Text { text } = block { Some(text.as_str()) } else { None }
}

/// About how tall `entry` is, before it was ever measured: where the scroll bar is until it is.
fn guess(entry: &Entry) -> f32 {
    match entry {
        Entry::User { text, .. } => 70.0 + (text.len() / 90) as f32 * 24.0,
        Entry::Reply(reply) => 40.0 + reply.blocks.len() as f32 * 32.0,
        Entry::Summary { .. } | Entry::Note { .. } => 34.0,
    }
}

/// How much of a long brief of the lead's shows until it is opened.
const BRIEF_FOLD: f32 = 168.0;
/// Widest the user's bubble gets, as a share of the column.
const BUBBLE_SHARE: f32 = 0.78;
/// Most files a run of replies changed that are listed under it by name.
const TOUCHED_SHOWN: usize = 8;
/// Most of a tool's output shown when its row is open, in characters.
const DETAIL_CHARS: usize = 6_000;
/// The style of tool details: small monospace.
const DETAIL: Style = Style::mono(12.5);

/// How long one frame may spend measuring what is out of view: at a new
/// width (the window is being resized), or for the first time (a long
/// conversation was just opened). The rest keeps what is known of it for
/// now and follows in the next frames.
const RELAYOUT_BUDGET: Duration = Duration::from_millis(2);

/// Layout keys of what a subagent said and did start here, far from any entry's index.
const SUB_KEYS: usize = 1 << 62;
/// The layout key, within a subagent, of what it was asked: no block's, and neither of the two a block's row has.
const BRIEF_KEY: usize = usize::MAX / 4;

/// The layout key of what went in and out of the tool call that is block `block`.
fn detail_key(block: usize) -> usize {
    usize::MAX - block
}

/// The layout key of the lines that call changed.
fn diff_key(block: usize) -> usize {
    usize::MAX / 2 - block
}

/// Whether `call` started a subagent. Not every call with news of a task
/// did: a command or a monitor sent to the background has some too (saved
/// sessions still hold such news), and none of a subagent's own messages.
pub(super) fn is_agent(call: &ToolUse) -> bool {
    // `agent` is an API agent's.
    matches!(call.name.as_str(), "Agent" | "Task" | "agent") || !call.sub.is_empty()
}

/// The subagent calls in `blocks`, those of subagents included, in order.
fn agents<'a>(blocks: &'a [Block], out: &mut Vec<&'a ToolUse>) {
    for block in blocks {
        if let Block::Tool(call) = block {
            if is_agent(call) {
                out.push(call);
            }
            agents(&call.sub, out);
        }
    }
}

/// The subagent calls of the replies among `entries`, in order.
fn calls_in<'a>(entries: &'a [Entry], out: &mut Vec<&'a ToolUse>) {
    for entry in entries {
        if let Entry::Reply(reply) = entry {
            agents(&reply.blocks, out);
        }
    }
}

/// Where the latest turn in `entries` begins: after the user's last message.
fn turn_start(entries: &[Entry]) -> usize {
    entries.iter().rposition(|entry| matches!(entry, Entry::User { .. })).map_or(0, |at| at + 1)
}

/// The subagents of one turn (what the agent did between two of the user's
/// messages): the turn the `open` one is in, or the latest. Turns are gone
/// through from the latest back, so the latest costs only itself.
fn turn_agents<'a>(entries: &'a [Entry], open: Option<&str>) -> Vec<&'a ToolUse> {
    let (mut end, mut latest) = (entries.len(), None);
    loop {
        let before = &entries[..end];
        let start = turn_start(before);
        let mut turn = Vec::new();
        calls_in(&before[start..], &mut turn);
        if open.is_none_or(|open| turn.iter().any(|call| call.id == open)) {
            return turn;
        }
        latest.get_or_insert(turn);
        if start == 0 {
            return latest.unwrap_or_default();
        }
        end = start - 1;
    }
}

/// Whether the subagent `call` started is still at work: its call has not
/// returned or, for one sent to the background (whose call returns at
/// once), its latest news is not of an end. The words are the ones
/// `atroxabot_core`'s Claude engine writes into `activity`.
fn at_work(call: &ToolUse) -> bool {
    let ended = ["Done", "Failed", "Stopped"].iter().any(|end| call.activity.starts_with(end));
    !ended && (call.output.is_none() || !call.activity.is_empty())
}

/// Three dots that move one after the other, and what they stand for. Returns where they end.
fn draw_alive(p: &mut Painter, ui: &Ui, (x, y, width): (f32, f32, f32), color: Color, label: &str) -> f32 {
    let t = p.theme;
    for dot in 0..3u8 {
        // Still for less motion: three dots in a row, half lit.
        let lift = ui.motion().map_or(0.0, |time| {
            let phase = (time * 1.6 - f32::from(dot) * 0.18).rem_euclid(1.0);
            (phase * std::f32::consts::PI).sin().max(0.0)
        });
        let at = Rect::new(x + f32::from(dot) * 11.0, y + 7.0 - 3.0 * lift, 6.0, 6.0);
        p.rect(at, mix(t.text_faint, color, if ui.still { 0.5 } else { lift }), 3.0);
    }
    let mut label = p.layout(label, theme::SMALL, None);
    label.truncate(p.fonts, width - 42.0);
    p.text(&label, x + 42.0, y + 1.0, t.text_faint);
    y + 30.0
}

/// A subagent its Claude Code says is at work outside a turn's wait (sent to
/// the background, or taken up again by a message to it), from whichever
/// turn started it. It goes with the process: nothing of it is saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Working {
    /// The id of the call that started it.
    pub id: String,
    /// What it is listed as, read from its call once; empty when the call was not found.
    pub label: String,
}

/// The call `id` among `blocks`, those of subagents included, the latest first.
fn find_call<'a>(blocks: &'a [Block], id: &str) -> Option<&'a ToolUse> {
    blocks.iter().rev().find_map(|block| match block {
        Block::Tool(call) if call.id == id => Some(call),
        Block::Tool(call) => find_call(&call.sub, id),
        _ => None,
    })
}

/// The session's subagents, as the side panel lists them.
#[derive(Default)]
pub(super) struct Subagents {
    /// Those at work in the order they were started, then those that ended, the newest first; no more of
    /// them than were asked for.
    pub rows: Vec<Subagent>,
    /// How many there are, listed or not.
    pub count: usize,
    /// How many of all are at work.
    pub working: usize,
}

/// A subagent of an earlier turn, as read from its call.
struct Earlier {
    id: Rc<str>,
    label: Rc<str>,
    failed: bool,
    /// Its call has not returned: it is at work if its turn still is.
    waits: bool,
}

/// A subagent of the session, as the side panel lists it.
pub(super) struct Subagent {
    /// The id of the call that started it.
    pub id: Rc<str>,
    /// What it was started for.
    pub label: Rc<str>,
    /// Whether it is still at work.
    pub running: bool,
    /// Whether it failed.
    pub failed: bool,
    /// Whether it is the one open in the conversation's place.
    pub open: bool,
    /// Whether it can be opened there: the call that started it was found.
    pub opens: bool,
}

/// A task the session's Claude Code runs in the background that is no
/// subagent (a command, a monitor), while it runs. It goes with the
/// process: nothing of it is saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Background {
    /// The id of the call that started it.
    pub id: String,
    /// What it was started for; empty when not said.
    pub what: String,
}

/// How a subagent is doing, as a small mark centred on `at`: a pulsing dot
/// while it works, a warning when it failed, its icon in `ink` otherwise.
pub(super) fn agent_mark(p: &mut Painter, ui: &Ui, at: (f32, f32), (running, failed): (bool, bool), ink: Color) {
    let t = p.theme;
    if running {
        let pulse = ui.motion().map_or(1.0, |time| 0.5 + 0.5 * (time * 4.0).sin());
        p.rect(Rect::new(at.0 - 3.0, at.1 - 3.0, 6.0, 6.0), fade(t.text, 0.35 + 0.65 * pulse), 3.0);
    } else if failed {
        icon::draw(p, icon::ALERT, at, 12.0, t.danger);
    } else {
        icon::draw(p, icon::BOT, at, 12.0, ink);
    }
}

/// A subagent's kind, what it was started for (or what a message to it is about, where that is the only call
/// known of it), and what it was asked: from its call's input.
fn agent_brief(call: &ToolUse) -> (String, String, String) {
    let input = serde_json::from_str::<Value>(&call.input).unwrap_or(Value::Null);
    let text = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
    let kind = text("subagent_type");
    let about = Some(text("description")).filter(|about| !about.is_empty()).unwrap_or_else(|| text("summary"));
    (if kind.is_empty() { call.name.clone() } else { kind }, about, text("prompt"))
}

/// How far a selection dragged past the top or bottom of `area` moves the
/// view this frame: faster the further past it the mouse is.
fn drag_past(ui: &Ui, area: Rect) -> f32 {
    past(ui.mouse.1, area.y, area.bottom()) * ui.dt * DRAG_SCROLL
}

/// A dot circling `at`: still running. Held at the top for less motion.
pub(super) fn spinner(p: &mut Painter, ui: &Ui, at: (f32, f32), color: Color) {
    let angle = ui.motion().map_or(-std::f32::consts::FRAC_PI_2, |time| time * 5.0);
    let dot = (at.0 + angle.cos() * 5.0, at.1 + angle.sin() * 5.0);
    p.rect(Rect::new(dot.0 - 2.0, dot.1 - 2.0, 4.0, 4.0), color, 2.0);
    p.bordered(Rect::new(at.0 - 6.5, at.1 - 6.5, 13.0, 13.0), fade(color, 0.0), 6.5, 1.0, fade(color, 0.25));
}

/// A small icon button under or beside a message, `shown` (`0..=1`) of its faint ink until the
/// mouse is on it. Returns whether it was clicked.
fn quiet_button(p: &mut Painter, ui: &mut Ui, at: Rect, glyph: char, shown: f32) -> bool {
    let t = p.theme;
    let over = ui.hovered(at) && p.clip().contains(ui.mouse);
    let ink = if over { t.text } else { fade(t.text_faint, shown) };
    icon::draw(p, glyph, (at.x + at.w * 0.5, at.y + at.h * 0.5), 14.0, ink);
    if over {
        ui.cursor = CursorIcon::Pointer;
    }
    over && ui.clicked(at)
}

/// How many characters of a note are laid out: more than the widest column shows of them.
const NOTE_SHOWN: usize = 320;
/// How many characters of a note its tooltip holds.
const NOTE_TOLD: usize = 600;
/// How much of the rule is kept at either side of a note, however long the note is.
const NOTE_RULE: f32 = 28.0;

/// The first `most` characters of `text` as one line: a line break or a tab is a blank, and an
/// ellipsis stands for what is past them. `text` itself when it is such a line already.
fn one_line(text: &str, most: usize) -> Cow<'_, str> {
    let end = text.char_indices().nth(most).map_or(text.len(), |(at, _)| at);
    let shown = &text[..end];
    if end == text.len() && !shown.contains(char::is_control) {
        return Cow::Borrowed(text);
    }
    let mut line: String = shown.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    if end < text.len() {
        line.push('…');
    }
    Cow::Owned(line)
}

/// What the tooltip of a note says: all of it, as it was written, up to [`NOTE_TOLD`] characters.
fn note_told(text: &str) -> String {
    match text.char_indices().nth(NOTE_TOLD) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// The words of a note in a column `width` wide: one line, cut to leave some of the rule at
/// either side. A note is the agent's or a tool's to word, and may be a whole command.
/// Also whether it shows less than `text` says.
fn note_line(p: &Painter, text: &str, width: f32) -> (TextLayout, bool) {
    let line = one_line(text, NOTE_SHOWN);
    let mut note = p.layout(&line, theme::TINY, None);
    let room = (width - 2.0 * (NOTE_RULE + 12.0)).max(0.0);
    let cut = matches!(line, Cow::Owned(_)) || note.width() > room;
    note.truncate(p.fonts, room);
    (note, cut)
}

/// A line between messages saying `text`. Returns where the next entry starts, and where the
/// words are when they show less than `text` says: the whole of it is for a tooltip there.
fn divider(p: &mut Painter, text: &str, (x, y, width): (f32, f32, f32)) -> (f32, Option<Rect>) {
    let t = p.theme;
    let (note, cut) = note_line(p, text, width);
    let mid = y + 8.0;
    let rule = ((width - note.width() - 24.0) * 0.5).max(0.0);
    p.rect(Rect::new(x, mid, rule, 1.0), t.border, 0.0);
    p.rect(Rect::new(x + width - rule, mid, rule, 1.0), t.border, 0.0);
    let words = Rect::new(x + (width - note.width()) * 0.5, y, note.width(), note.height());
    // A column with no room for even the ellipsis shows the rule's place only.
    if words.w > width {
        return (y + 34.0, None);
    }
    p.text(&note, words.x, words.y, t.text_faint);
    (y + 34.0, cut.then_some(words))
}

/// One end of what is marked: where its block comes in the order drawn,
/// the block, and a place in its text.
type Mark = (usize, (usize, usize), DocPos);

/// Text marked with the mouse, in as many blocks as the drag passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Marked {
    /// Where the drag began.
    from: Mark,
    /// Where it is now.
    to: Mark,
}

impl Marked {
    /// What is marked of the block drawn `rank`th, whose text ends at
    /// `end`: `None` when nothing of it is.
    fn within(&self, rank: usize, end: DocPos) -> Option<(DocPos, DocPos)> {
        let (a, b) = ((self.from.0, self.from.2), (self.to.0, self.to.2));
        let (first, last) = if a <= b { (a, b) } else { (b, a) };
        if rank < first.0 || rank > last.0 {
            return None;
        }
        let from = if rank == first.0 { first.1 } else { (0, 0) };
        let to = if rank == last.0 { last.1 } else { end };
        (from < to).then_some((from, to))
    }
}

/// What a session's replies used, told apart: what the side panel's numbers open into.
#[derive(Default)]
pub(super) struct Spread {
    /// Its tool calls, by tool.
    pub calls: Calls,
    /// What each model used, the most tokens first.
    pub models: Vec<(String, Tally)>,
}

/// A laid-out piece of the conversation and the text length it was made from.
struct Cached {
    doc: Doc,
    len: usize,
}

/// A message that waits for its session: its words, whether it was spoken, and the files that go with it.
pub(super) type Queued = (String, bool, Vec<String>);

/// An open session.
pub(super) struct Thread {
    /// The session, kept current by the engine's events.
    pub session: Session,
    /// Whether its messages are in memory (a saved one loads on opening).
    pub loaded: bool,
    /// Whether a turn is running.
    pub busy: bool,
    /// What the engine says it is doing; empty when nothing special.
    pub status: String,
    /// Tool calls waiting for the user's approval, oldest first.
    pub asks: Vec<Ask>,
    /// What goes once the running turn has stopped, or once the session's messages are read, in the
    /// order it was sent.
    pub queued: Vec<Queued>,
    /// Messages the user sent while the agent worked, oldest first, until
    /// it takes them in (`queue.rs`).
    pub follow_ups: Vec<Waiting>,
    /// How many of them Claude Code answers next, in turns of their own.
    pub more: u64,
    /// How many such turns are still to come, while none of them has begun.
    pub due: u64,
    /// The turn is being stopped so that the agent reads them at once.
    pub hurry: bool,
    /// How many tokens the context held when its engine was last asked, during a turn, what it holds.
    pub context_asked: u64,
    /// When the running turn started.
    pub started: Option<Instant>,
    /// The user stopped the running turn: how it ends is not a problem.
    pub stopping: bool,
    /// When the user pressed Stop for it: pressed again a while later, the turn ends in the app.
    pub stop_asked: Option<Instant>,
    /// The subagent shown in the conversation's place, by the id of the call that started it.
    pub sub: Option<String>,
    /// That subagent's view, and whether it stays at its newest words.
    sub_scroll: Scroll,
    sub_follow: bool,
    /// The opened subagent is not drawn yet: its first frame only measures, so it opens at its end.
    sub_fresh: bool,
    scroll: Scroll,
    /// Not drawn yet: its first frame only measures, so it opens at its end.
    fresh: bool,
    /// Whether the view stays at the newest message as it grows.
    pub follow: bool,
    /// Layouts by (entry, block), and by [`detail_key`], [`diff_key`] and [`BRIEF_KEY`] in the block's place.
    cache: HashMap<(usize, usize), Cached>,
    /// What each tool call's row shows, by (entry, block).
    rows: HashMap<(usize, usize), Row>,
    /// What each subagent is and is for, by the id of the call that started it.
    briefs: RefCell<HashMap<String, Rc<Brief>>>,
    /// Counts the changes of the session's messages other than more words: what its replies
    /// used hangs on them.
    revision: u64,
    /// Counts those of them that are the agent's own, not a subagent's: its task list hangs on them.
    listed: u64,
    /// The agent's task list, as last worked out.
    todos: RefCell<Summed<Rc<Vec<Todo>>>>,
    /// What its replies used, as last summed.
    total: Cell<Summed<Tally>>,
    /// The skills it holds, as last read from its messages.
    skills: RefCell<Summed<Rc<Vec<Loaded>>>>,
    /// The subagents of the turns before the latest, as last read from its messages.
    earlier: RefCell<Summed<Rc<Vec<Earlier>>>>,
    /// All its subagents are listed in the side panel, not only the first few.
    pub all_agents: bool,
    /// What its replies used told apart, as last worked out.
    spread: RefCell<Summed<Rc<Spread>>>,
    /// Reasoning and tool rows the user opened.
    pub open: HashSet<(usize, usize)>,
    /// What was opened or folded last, until it came to rest.
    turned: Option<Turned>,
    /// The code block last copied and when, to show "Copied" for a moment.
    copied: Option<((usize, usize), usize, f32)>,
    /// Text marked with the mouse.
    selection: Option<Marked>,
    /// Whether a drag is extending the selection.
    selecting: bool,
    /// The blocks text can be marked in, in the order they were last drawn,
    /// and how many of them this frame has drawn so far.
    order: Vec<(usize, usize)>,
    drawn: usize,
    /// What the agent's task list says it is doing, while a turn runs.
    doing: String,
    /// The runs of steps that fold into a line (`steps.rs`).
    steps: Steps,
    /// What each entry was like when last drawn: one out of view is left alone.
    seen: Vec<Seen>,
    /// Until when this frame measures what is out of view (anew at another
    /// width, or for the first time).
    deadline: Option<Instant>,
    /// Something out of view is not measured yet: the next frame goes on with it.
    behind: bool,
    /// How many frames it has been measured in without being shown, since it was opened.
    opening: u8,
    /// A picture of the conversation that was just clicked, for the shell to open whole.
    pub clicked_picture: Option<String>,
    /// A diagram of the conversation that was just clicked, for the shell to open large: its text.
    pub clicked_diagram: Option<String>,
    /// A link to a file that is not there was just clicked: what it named, for the shell to say.
    pub missing_file: Option<String>,
    /// The search of what the conversation shows, while its bar is open (`find.rs`).
    pub find: Option<Find>,
    /// That search came from the search window, which found its words in
    /// the messages as they were written: if the conversation shows them
    /// nowhere (they stand in Markdown's marks), the message is shown.
    find_first: bool,
    /// The files each run of replies changed (their path, lines added and
    /// lines removed), by the index of the run's last reply, with the
    /// weight of the calls they were gathered from: listed under the run.
    touched: HashMap<usize, Gathered>,
    /// A file of such a list that was just clicked (the run's last reply,
    /// and the file), for the shell to show what the run did to it.
    pub clicked_change: Option<(usize, String)>,
    /// The fork button of a message that was just clicked, for the shell to open the fork.
    pub clicked_fork: Option<Cut>,
    /// What each tool call that came into view did to a pull request ([`Thread::pull`]).
    pulls: HashMap<(usize, usize), PullCard>,
    /// What each call of a lead's that came into view is about ([`Thread::work`]).
    works: HashMap<(usize, usize), WorkCard>,
    /// A session a lead's conversation names that was just clicked, for the shell to open.
    pub clicked_session: Option<String>,
    /// What GitHub was asked about for a card ([`PullEvent::ask`]), each once, with what it
    /// answered: a card that is read again (the entries moved) takes it from here.
    asked_pulls: HashMap<String, Option<PullRequest>>,
    /// What is to be asked of GitHub for a card, for the shell to ask.
    pub wanted_pulls: Vec<String>,
    /// Whether the Claude process the last message went to guesses the
    /// next message: a process keeps that from its start, so another
    /// choice needs a new process. `None` before the first message.
    pub guessing: Option<bool>,
    /// Whether an account's process is taken to be up
    /// for it: a message went to one, and it was not closed and did not end
    /// since. One left with nothing to do is closed after a while (`warm.rs`).
    pub live: bool,
    /// When the user last left it for another session, in Unix seconds; 0 if never.
    pub left: u64,
    /// What Claude Code guesses the user writes next, since the last turn
    /// ended: shown in the empty message box, taken with Tab (`composer.rs`).
    pub suggestion: Option<String>,
    /// The provider the last message went to, which its turn runs on; empty before the first.
    pub sent_on: String,
    /// Where in the conversation the last turn began: what the user sent meanwhile is part of it.
    pub began: usize,
    /// The account's usage limit stopped the running turn, as its agent said.
    pub limited: bool,
    /// The account was refused during the running turn (it may still have
    /// gone on, on extra usage): a turn that fails now failed for it.
    pub refused: bool,
    /// The usage limit stopped the session, which goes on by itself then (`limits.rs`).
    pub resume: Option<Resume>,
    /// How many turns in a row a usage limit stopped.
    pub tries: u32,
    /// What its Claude Code runs in the background, oldest first: while
    /// there is any, the process is not closed by itself (`mod.rs`).
    pub background: Vec<Background>,
    /// The subagents its process says are at work outside a turn's wait,
    /// oldest first; `None` while the process has not said (it is none of
    /// Claude Code's, or it has not run a turn), when what its subagents'
    /// calls say is all there is to go by. While there is any, the process
    /// is not closed by itself.
    pub working: Option<Vec<Working>>,
    /// The commands and skills its agent's process offers in the session's
    /// folder (its project's own among them), each a name and a line on
    /// it; `None` until a process of it has said.
    pub commands: Option<Vec<(String, String)>>,
    /// What goes on between it and the sessions it leads, or is led by (`lead.rs`).
    pub desk: Desk,
    /// What the running tool call is on, in words ([`Thread::doing_now`]): of the call with this id, when
    /// its input was this long.
    call_said: RefCell<Option<(String, usize, String)>>,
}

impl Thread {
    /// A session whose messages are in memory.
    pub fn new(session: Session) -> Self {
        Self {
            session,
            loaded: true,
            busy: false,
            status: String::new(),
            asks: Vec::new(),
            queued: Vec::new(),
            follow_ups: Vec::new(),
            more: 0,
            due: 0,
            hurry: false,
            context_asked: 0,
            started: None,
            stopping: false,
            stop_asked: None,
            sub: None,
            sub_scroll: Scroll::default(),
            sub_follow: true,
            sub_fresh: false,
            scroll: Scroll::default(),
            fresh: true,
            follow: true,
            cache: HashMap::new(),
            rows: HashMap::new(),
            steps: Steps::default(),
            turned: None,
            briefs: RefCell::default(),
            revision: 0,
            listed: 0,
            todos: RefCell::default(),
            earlier: RefCell::default(),
            all_agents: false,
            total: Cell::default(),
            skills: RefCell::default(),
            spread: RefCell::default(),
            open: HashSet::new(),
            copied: None,
            selection: None,
            selecting: false,
            order: Vec::new(),
            drawn: 0,
            doing: String::new(),
            seen: Vec::new(),
            deadline: None,
            behind: false,
            opening: 0,
            clicked_picture: None,
            clicked_diagram: None,
            missing_file: None,
            find: None,
            find_first: false,
            touched: HashMap::new(),
            clicked_change: None,
            clicked_fork: None,
            pulls: HashMap::new(),
            works: HashMap::new(),
            clicked_session: None,
            asked_pulls: HashMap::new(),
            wanted_pulls: Vec::new(),
            guessing: None,
            live: false,
            left: 0,
            suggestion: None,
            sent_on: String::new(),
            began: usize::MAX,
            limited: false,
            refused: false,
            resume: None,
            tries: 0,
            background: Vec::new(),
            working: None,
            commands: None,
            desk: Desk::default(),
            call_said: RefCell::default(),
        }
    }

    /// A saved session whose messages are being read. Until they are in
    /// it shows what the sidebar `known` of it: whose it is, its title, and
    /// the provider, model and effort it was left with.
    pub fn loading(known: &SessionSummary) -> Self {
        let mut thread = Self::new(Session {
            id: known.id.clone(),
            agent: known.agent.clone(),
            title: known.title.clone(),
            provider: known.provider.clone(),
            model: known.model.clone(),
            effort: known.effort.clone(),
            lead: known.lead.then(Lead::default),
            led: known.led.clone(),
            ..Session::default()
        });
        thread.loaded = false;
        thread
    }

    /// What its agent is doing, in a few words: what the engine says, the task in hand, or the tool that
    /// runs. Empty when nothing says it.
    pub fn doing_now(&self) -> String {
        if !self.status.is_empty() {
            return self.status.clone();
        }
        let todos = self.todos();
        if let Some(todo) = todos.iter().find(|todo| todo.state == TodoState::Active) {
            return if todo.doing.is_empty() { todo.subject.clone() } else { todo.doing.clone() };
        }
        let Some(Entry::Reply(reply)) = self.session.entries.last() else { return String::new() };
        let running = reply.blocks.iter().rev().find_map(|block| match block {
            Block::Tool(call) if call.output.is_none() => Some(call),
            _ => None,
        });
        let Some(call) = running else { return String::new() };
        // Shown on every frame while it runs, and read from the call once: more of its input is another reading.
        let read = (call.id.as_str(), call.input.len());
        if let Some((id, len, words)) = &*self.call_said.borrow()
            && (id.as_str(), *len) == read
        {
            return words.clone();
        }
        let input = serde_json::from_str::<Value>(&call.input).unwrap_or(Value::Null);
        let words = one_line(&tools::doing(&call.name, &input), 120).into_owned();
        *self.call_said.borrow_mut() = Some((call.id.clone(), call.input.len(), words.clone()));
        words
    }

    /// Why its last turn failed; empty when it did not, or while its messages are being read.
    pub fn trouble(&self) -> &str {
        match self.session.entries.last() {
            Some(Entry::Reply(reply)) => reply.trouble(),
            _ => "",
        }
    }

    /// Whether a tool call of the agent's own is running (or waits for the
    /// user's approval): what the user sends now, it reads once it is done.
    pub fn tools_running(&self) -> bool {
        let Some(Entry::Reply(reply)) = self.session.entries.last() else { return false };
        reply.blocks.iter().any(|block| matches!(block, Block::Tool(call) if call.output.is_none()))
    }

    /// Whether its agent is at work: in a turn, or on something it runs in
    /// the background (a command, or a subagent that goes on after the turn
    /// ends or is stopped), which Claude Code answers in a turn of its own
    /// once it ends. Its process is not closed by itself meanwhile.
    pub fn at_work(&self) -> bool {
        !self.background.is_empty()
            || self.works()
            || (self.working.is_none()
                && self.live
                && turn_agents(&self.session.entries, None).into_iter().any(at_work))
    }

    /// The subagents its process says are at work outside a turn's wait: after the turn that sent them ended,
    /// they are all of it that still works.
    pub fn helpers(&self) -> &[Working] {
        self.working.as_deref().unwrap_or_default()
    }

    /// Whether it shows as working: in a turn, or with subagents that go on after one. A command left
    /// running, which may take all day, only shows as there ([`Thread::at_work`]).
    pub fn works(&self) -> bool {
        self.busy || !self.helpers().is_empty()
    }

    /// Whether the subagent `call` started is at work. Where its process
    /// says which subagents work outside a turn's wait, that and a turn's
    /// own wait for its call decide, whichever turn started it, and nothing
    /// a call kept from an earlier process does; elsewhere `otherwise`
    /// (there is a turn or a process to work in) and what its call says.
    fn running(&self, call: &ToolUse, otherwise: bool) -> bool {
        match &self.working {
            Some(working) => {
                working.iter().any(|working| working.id == call.id)
                    || (self.busy && call.output.is_none() && at_work(call))
            }
            None => otherwise && at_work(call),
        }
    }

    /// The process said which subagents are at work outside a turn's wait:
    /// `ids`, by the call that started each. One it names for the first
    /// time is looked up once, for what it is listed as (again while its
    /// call is not found: the messages may still be being read).
    pub fn subagents_at_work(&mut self, ids: Vec<String>) {
        let known = self.working.take().unwrap_or_default();
        let working = ids
            .into_iter()
            .map(|id| {
                if let Some(known) = known.iter().find(|known| known.id == id && !known.label.is_empty()) {
                    return known.clone();
                }
                let call = self.session.entries.iter().rev().find_map(|entry| match entry {
                    Entry::Reply(reply) => find_call(&reply.blocks, &id),
                    _ => None,
                });
                let label = call.map(|call| self.brief(call).label().to_owned()).unwrap_or_default();
                Working { id, label }
            })
            .collect();
        self.working = Some(working);
    }

    /// A turn starts: the view follows it.
    /// Page Up and Page Down: moves what is shown (the conversation, or the subagent open in its
    /// place) by a page, or with `whole` to its start or its end. Going up lets go of the newest
    /// message, as the wheel does, and arriving at the end follows it again.
    pub fn page(&mut self, down: bool, whole: bool) {
        let (scroll, follow) = match self.sub {
            Some(_) => (&mut self.sub_scroll, &mut self.sub_follow),
            None => (&mut self.scroll, &mut self.follow),
        };
        if whole {
            scroll.head_for(down);
        } else {
            scroll.page(if down { 1.0 } else { -1.0 });
        }
        *follow = down && scroll.at_end();
    }

    pub fn begin_turn(&mut self) {
        self.busy = true;
        // A guess at what comes after the last turn is no use once another runs.
        self.suggestion = None;
        (self.stopping, self.stop_asked) = (false, None);
        (self.limited, self.refused) = (false, false);
        // Whom a stop was of is said of the turn it stopped, and of none after it.
        self.desk.stopped_by_lead = false;
        // Whatever started it, the session is not waiting to go on any more.
        self.resume = None;
        self.follow = true;
        self.status.clear();
        self.started = Some(Instant::now());
    }

    /// The session's messages changed in a way that what is worked out from them
    /// ([`Thread::todos`], [`Thread::total`]) may have too.
    pub fn touch(&mut self) {
        self.revision += 1;
        self.listed += 1;
    }

    /// The engine said `event`, which the session has taken in. More words
    /// change nothing that is worked out from it, nor does what the turn
    /// used so far (it is added as it is read, see [`Thread::total`]), and
    /// what a subagent does is no part of the agent's own task list.
    pub fn heard(&mut self, event: &AgentEvent) {
        let words = |event: &AgentEvent| matches!(event, AgentEvent::Text(_) | AgentEvent::Thinking(_));
        match event {
            AgentEvent::Spending { .. } => {}
            AgentEvent::Sub { event, .. } if words(event) => {}
            AgentEvent::Sub { .. } => self.revision += 1,
            event if words(event) => {}
            _ => self.touch(),
        }
    }

    /// The agent's task list ([`Session::todos`]): worked out when a tool
    /// call of its own came or was answered, not at every frame.
    pub fn todos(&self) -> Rc<Vec<Todo>> {
        let stamp = (self.listed, self.session.entries.len());
        let mut kept = self.todos.borrow_mut();
        match kept.as_ref() {
            Some((of, todos)) if *of == stamp => Rc::clone(todos),
            _ => {
                let todos = Rc::new(self.session.todos());
                *kept = Some((stamp, Rc::clone(&todos)));
                todos
            }
        }
    }

    /// The skills the conversation holds ([`atroxabot_core::skills::loaded`]), the newest first:
    /// read from its messages when a call of the agent's own came or was answered, or what its
    /// context holds was said, not at every frame.
    pub fn skills(&self) -> Rc<Vec<Loaded>> {
        let stamp = (self.listed, self.session.entries.len());
        let mut kept = self.skills.borrow_mut();
        match kept.as_ref() {
            Some((of, skills)) if *of == stamp => Rc::clone(skills),
            _ => {
                let skills = Rc::new(atroxabot_core::skills::loaded(&self.session));
                *kept = Some((stamp, Rc::clone(&skills)));
                skills
            }
        }
    }

    /// What the session's replies used, told apart by tool and by model: worked out when it is
    /// looked at (the mouse rests on the side panel's number) and its messages changed since.
    pub fn spread(&self) -> Rc<Spread> {
        let stamp = (self.revision, self.session.entries.len());
        let mut kept = self.spread.borrow_mut();
        match kept.as_ref() {
            Some((of, spread)) if *of == stamp => Rc::clone(spread),
            _ => {
                let models = Ledger::collect(std::slice::from_ref(&self.session)).summary(0).models;
                let spread = Rc::new(Spread { calls: Calls::of(&self.session), models });
                *kept = Some((stamp, Rc::clone(&spread)));
                spread
            }
        }
    }

    /// What the session used so far: its replies, summed when its messages
    /// changed and not at every frame, and what the turn under way used by
    /// now ([`Session::spending`]), which is a few numbers.
    pub fn total(&self) -> Tally {
        let stamp = (self.revision, self.session.entries.len());
        let mut total = match self.total.get() {
            Some((of, total)) if of == stamp => total,
            _ => {
                let total = Tally::of(&self.session);
                self.total.set(Some((stamp, total)));
                total
            }
        };
        let now = self.session.spending.used();
        total.input += now.input_tokens;
        total.output += now.output_tokens;
        total.cached += now.cached_tokens;
        total.written += now.cache_write_tokens;
        total
    }

    /// The turn is over; a problem no reply carries is shown on the last one.
    pub fn end_turn(&mut self, problem: Option<String>) {
        self.touch();
        self.busy = false;
        self.asks.clear();
        self.status.clear();
        self.started = None;
        self.stop_asked = None;
        let stopped = std::mem::take(&mut self.stopping);
        // Changed only where there is something to change: a reply left alone stays shared with what
        // was last saved of it.
        if let Some(Entry::Reply(reply)) = self.session.entries.last_mut() {
            if stopped {
                // Being interrupted is what was asked for, not a failure.
                if !reply.problem.is_empty() {
                    Arc::make_mut(reply).problem.clear();
                }
            } else if let Some(problem) = problem
                && reply.problem.is_empty()
            {
                Arc::make_mut(reply).problem = problem;
            }
        }
    }

    /// The waiting messages the engine was asked for back, out of the line.
    pub fn take_asked(&mut self) -> Vec<Waiting> {
        self.follow_ups.extract_if(.., |waiting| matches!(waiting.back, Back::Asked { .. })).collect()
    }

    /// Claude Code said a task of its runs in the background (`ended` false)
    /// or no longer does.
    pub fn background_task(&mut self, id: String, what: String, ended: bool) {
        if ended {
            self.background.retain(|task| task.id != id);
        } else if !self.background.iter().any(|task| task.id == id) {
            self.background.push(Background { id, what });
        }
    }

    /// The process ends with tasks still running in the background: a line
    /// in the conversation says each was stopped (between turns only, as a
    /// running reply is written at the end). Returns whether any was, for
    /// the session to be saved.
    pub fn background_lost(&mut self) -> bool {
        let lost = std::mem::take(&mut self.background);
        let agents = self.working.take().unwrap_or_default();
        if self.busy {
            return false;
        }
        self.touch();
        for agent in &agents {
            // Its card says how it ended, not what it was doing then.
            if let Some(call) = self.session.find_tool(&agent.id) {
                "Stopped with the agent's process".clone_into(&mut call.activity);
            }
            let text = if agent.label.is_empty() {
                "A subagent was stopped with the agent's process".to_owned()
            } else {
                format!("A subagent was stopped with the agent's process: {}", agent.label)
            };
            self.session.entries.push(Entry::Note { text });
        }
        for task in &lost {
            let text = if task.what.is_empty() {
                "A background task was stopped with the agent's process".to_owned()
            } else {
                format!("A background task was stopped with the agent's process: {}", task.what)
            };
            self.session.entries.push(Entry::Note { text });
        }
        !lost.is_empty() || !agents.is_empty()
    }

    /// Opens the reasoning or tool row at (entry, block), as a click would.
    #[cfg(test)]
    pub fn open_block(&mut self, entry: usize, block: usize) {
        self.open.insert((entry, block));
    }

    /// Opens the last run of steps, or folds it, as a click on its line would.
    #[cfg(test)]
    pub fn turn_steps(&mut self, ui: &mut Ui) {
        self.steps.turn_last(ui);
    }

    /// Whether the reply being written has words in it: what a call has spoken of it.
    pub fn saying(&self) -> bool {
        let Some(Entry::Reply(reply)) = self.session.entries.last() else { return false };
        reply.blocks.iter().any(|block| matches!(block, Block::Text { .. }))
    }

    /// The reply being written was taken back ([`AgentEvent::TakenBack`], which the session has
    /// taken in): what was kept of it goes, and of nothing else, so that what the user opened,
    /// marked and looks for stays as it is while a request is sent again.
    pub fn took_back(&mut self) {
        // The entry that went was the last one: another may take its place.
        let gone = self.session.entries.len();
        self.cache.retain(|&(entry, _), _| entry < gone);
        self.rows.retain(|&(entry, _), _| entry < gone);
        self.pulls.retain(|&(entry, _), _| entry < gone);
        self.works.retain(|&(entry, _), _| entry < gone);
        self.touched.retain(|&entry, _| entry < gone);
        self.open.retain(|&(entry, _)| entry < gone);
        self.steps.forget_from(gone);
        self.seen.truncate(gone);
        if self.selection.is_some_and(|marked| marked.from.1.0 >= gone || marked.to.1.0 >= gone) {
            self.selection = None;
        }
        if let Some(find) = &mut self.find {
            find.forget_from(gone);
        }
    }

    /// Entries moved (a summary was inserted): every layout is made again.
    pub fn invalidate(&mut self) {
        self.touch();
        self.cache.clear();
        self.rows.clear();
        self.pulls.clear();
        self.works.clear();
        self.touched.clear();
        self.seen.clear();
        self.open.clear();
        self.steps = Steps::default();
        self.selection = None;
        // What it found was in blocks that are others now.
        if let Some(find) = self.find.take() {
            self.find = Some(Find::new(find.editor.text(), find.focused));
        }
    }

    /// Opens the bar that finds `words` in the conversation, with the
    /// keyboard when `focused`. `first` when the search window found them
    /// in this session's messages: the view goes to the first of them.
    pub fn open_find(&mut self, words: &str, focused: bool, first: bool) {
        self.find = Some(Find::new(words, focused));
        self.find_first = first;
    }

    /// Follows a link that was clicked in a reply, or in a question the
    /// agent asks: one online (or an email address) in the browser; one to
    /// a file or folder found from the session's folder there (a picture
    /// the app shows, whole over the screen); one to nothing that is there
    /// said by the shell.
    pub(super) fn open_link(&mut self, link: String, actions: &mut Vec<Action>) {
        // A session the lead names ([`lead::link`]) opens here.
        if let Some(session) = link.strip_prefix("session:") {
            self.clicked_session = Some(session.to_owned());
            return;
        }
        if ["https://", "http://", "mailto:"].iter().any(|scheme| link.starts_with(scheme)) {
            actions.push(Action::OpenLink(link));
            return;
        }
        match crate::doc::local_file(&link, &self.session.folder()) {
            Some(path) if crate::doc::is_picture(&path) => {
                self.clicked_picture = Some(path.to_string_lossy().into_owned());
            }
            Some(path) => actions.push(Action::OpenFile(path)),
            // An anchor in the reply itself, or another scheme: nothing to open.
            None if link.starts_with('#') || other_scheme(&link) => {}
            None => self.missing_file = Some(link),
        }
    }

    /// The Markdown layout of block `key`, made again when its text grew or
    /// the width changed; what was laid out before is reused where unchanged.
    /// The pictures it shows are found from the session's folder.
    fn markdown(&mut self, p: &Painter, key: (usize, usize), text: &str, width: f32, ink: u8) -> &mut Doc {
        let stale = self.cache.get(&key).is_none_or(|c| c.len != text.len() || !c.doc.fits(width, p.scale));
        if stale {
            let previous = self.cache.remove(&key).map(|c| c.doc);
            let folder = self.session.folder();
            let doc = Doc::markdown_in(p.fonts, text, (width, p.scale), ink, &folder, previous);
            self.cache.insert(key, Cached { doc, len: text.len() });
        }
        &mut self.cache.entry(key).or_insert_with(|| Cached { doc: Doc::default(), len: 0 }).doc
    }

    /// Has what was laid out laid out again: the words show differently now (streamer mode). What is out of
    /// view keeps its height until it is measured again, so the conversation stays where it is.
    pub fn lay_out_again(&mut self) {
        self.cache.clear();
        for seen in &mut self.seen {
            seen.fits = (0, 0);
        }
    }

    /// Whether this frame's time for measuring what is out of view is
    /// spent: the rest keeps what is known of it and follows in the next
    /// frames. Resizing the window, or opening a long conversation, then
    /// costs what is in view, not the whole conversation.
    fn spent(&self) -> bool {
        self.deadline.is_some_and(|deadline| Instant::now() >= deadline)
    }

    /// The plain layout of block `key` in `style`.
    fn plain(&mut self, p: &Painter, key: (usize, usize), text: &str, style: Style, width: f32) -> &mut Doc {
        let scale = p.scale;
        let outdated = self.cache.get(&key).is_none_or(|c| c.len != text.len() || !c.doc.fits(width, scale));
        if outdated {
            let doc = Doc::plain(p.fonts, text, style, width, p.scale);
            self.cache.insert(key, Cached { doc, len: text.len() });
        }
        &mut self.cache.entry(key).or_insert_with(|| Cached { doc: Doc::default(), len: 0 }).doc
    }

    /// What the row of the tool call `call` at `key` shows: its icon, what
    /// it was called on, and how many lines it added to a file and removed
    /// from it when it is one that changes a file (`change.rs`). Its input
    /// is read once for that, not at every frame.
    pub(super) fn row(&mut self, key: (usize, usize), call: &ToolUse) -> &Row {
        let known = self.rows.entry(key).or_default();
        if known.of != Some(call.input.len()) {
            let input = serde_json::from_str::<Value>(&call.input).unwrap_or(Value::Null);
            let (session, about) =
                lead::about(&call.name, &input).unwrap_or_else(|| (String::new(), tools::summary(&input)));
            *known = Row {
                of: Some(call.input.len()),
                icon: tool_icon(&call.name),
                about,
                session,
                changed: change::of(&call.name, &input).map(|change| (change.added, change.removed)),
            };
        }
        known
    }

    /// What the lead's call `call` at `key` is about, when it is one that has to do with one session: read
    /// from the call when it came and once it has answered, not at every frame.
    pub(super) fn work(&mut self, key: (usize, usize), call: &ToolUse) -> Option<Rc<Work>> {
        lead::tool(&call.name)?;
        let of = (call.input.len(), call.output.as_ref().map(String::len));
        if let Some((_, work)) = self.works.get(&key).filter(|(known, _)| *known == of) {
            return Some(Rc::clone(work));
        }
        let work = Rc::new(lead::work(call)?);
        self.works.insert(key, (of, Rc::clone(&work)));
        Some(work)
    }

    /// What the tool call `call` at `key` did to a pull request, if it says which one: read from
    /// the call once it has answered, not at every frame. What the call does not say is taken
    /// then too, so that a card is whole the first time it shows and never comes or goes after:
    /// from the calls before it that were about the same pull request (`earlier`: the
    /// conversation's entries before its reply, and that reply's blocks before the call), or else
    /// by having GitHub asked ([`Thread::wanted_pulls`]). A subagent's calls are not the
    /// conversation's and have no `earlier`: only GitHub can say more of them.
    pub(super) fn pull(
        &mut self,
        key: (usize, usize),
        call: &ToolUse,
        earlier: Option<(&[Entry], &[Block])>,
    ) -> Option<Rc<PullEvent>> {
        let of = (call.input.len(), call.output.as_ref()?.len());
        if let Some(known) = self.pulls.get(&key).filter(|known| known.of == of) {
            return known.event.clone();
        }
        let folder = self.session.folder();
        let mut event = pull::event(call, &folder);
        if let Some(event) = event.as_mut().filter(|event| event.wants()) {
            if let Some((entries, blocks)) = earlier {
                let before = entries.iter().rev().flat_map(|entry| match entry {
                    Entry::Reply(reply) => reply.blocks.iter().rev(),
                    _ => [].iter().rev(),
                });
                event.follow(blocks.iter().rev().chain(before), &folder);
            }
            if let Some(named) = event.ask().map(str::to_owned) {
                match self.asked_pulls.get(&named) {
                    Some(Some(found)) => event.learn(found),
                    Some(None) => {}
                    None => {
                        self.asked_pulls.insert(named.clone(), None);
                        self.wanted_pulls.push(named);
                    }
                }
            }
        }
        // One that cannot say which pull request it was about is no card: it would say nothing.
        let event = event.filter(PullEvent::tells).map(Rc::new);
        self.pulls.insert(key, PullCard { of, event: event.clone() });
        event
    }

    /// GitHub answered about the pull request a card names by `named`: the cards that miss
    /// something of it take it.
    pub fn pull_found(&mut self, named: &str, found: &PullRequest) {
        // Only what this conversation asked for: another session of the folder asked for its own.
        let Some(answer) = self.asked_pulls.get_mut(named) else { return };
        *answer = Some(found.clone());
        for card in self.pulls.values_mut() {
            if let Some(event) = card.event.as_mut().filter(|event| event.ask() == Some(named)) {
                Rc::make_mut(event).learn(found);
            }
        }
    }

    /// The cards of the tool calls that were drawn, in the order of the conversation.
    #[cfg(test)]
    pub fn pull_cards(&self) -> Vec<PullEvent> {
        let mut cards: Vec<_> = self.pulls.iter().filter_map(|(key, card)| Some((*key, card.event.clone()?))).collect();
        cards.sort_by_key(|(key, _)| *key);
        cards.into_iter().map(|(_, event)| (*event).clone()).collect()
    }

    /// The kind of the subagent `call` started and what it was started for.
    fn brief(&self, call: &ToolUse) -> Rc<Brief> {
        let mut briefs = self.briefs.borrow_mut();
        if let Some(known) = briefs.get(&call.id).filter(|known| known.of == call.input.len()) {
            return Rc::clone(known);
        }
        let (kind, description, _) = agent_brief(call);
        let brief = Rc::new(Brief { of: call.input.len(), kind, description });
        briefs.insert(call.id.clone(), Rc::clone(&brief));
        brief
    }

    /// What went into the tool call `call` and what came out of it, laid
    /// out for the detail of its row at `key`: its input (not of a call
    /// that `edited` a file, whose lines say it), then the first of its
    /// output.
    fn detail(&mut self, p: &Painter, key: (usize, usize), call: &ToolUse, edited: bool, width: f32) -> &mut Doc {
        let said = call.output.as_ref().map_or(0, |output| output.len() + 1);
        let of = call.input.len().wrapping_mul(31).wrapping_add(said);
        let scale = p.scale;
        let outdated = self.cache.get(&key).is_none_or(|c| c.len != of || !c.doc.fits(width, scale));
        if outdated {
            let mut detail = if edited {
                String::new()
            } else {
                let input = serde_json::from_str::<Value>(&call.input).unwrap_or(Value::Null);
                serde_json::to_string_pretty(&input).unwrap_or_else(|_| call.input.clone())
            };
            if let Some(output) = &call.output {
                let shown: String = output.chars().take(DETAIL_CHARS).collect();
                if !detail.is_empty() {
                    detail.push_str("\n\n");
                }
                detail.push_str(&shown);
                if shown.len() < output.len() {
                    detail.push_str("\n…");
                }
            }
            let doc = Doc::plain(p.fonts, &detail, DETAIL, width, scale);
            self.cache.insert(key, Cached { doc, len: of });
        }
        &mut self.cache.entry(key).or_insert_with(|| Cached { doc: Doc::default(), len: 0 }).doc
    }

    /// The lines `call` changed, laid out as a diff for the detail of its row at `key`.
    fn diff(&mut self, p: &Painter, key: (usize, usize), call: &ToolUse, width: f32) -> &mut Doc {
        let scale = p.scale;
        let outdated = self.cache.get(&key).is_none_or(|c| c.len != call.input.len() || !c.doc.fits(width, scale));
        if outdated {
            let input = serde_json::from_str::<Value>(&call.input).unwrap_or(Value::Null);
            let lines = change::of(&call.name, &input).map(|change| change.lines).unwrap_or_default();
            let doc = Doc::diff(p.fonts, &lines, DETAIL, width, scale);
            self.cache.insert(key, Cached { doc, len: call.input.len() });
        }
        &mut self.cache.entry(key).or_insert_with(|| Cached { doc: Doc::default(), len: 0 }).doc
    }

    /// What is marked in the conversation, if anything: the marked part of
    /// each block, a blank line between them.
    pub fn selected_text(&self) -> Option<String> {
        let marked = self.selection?;
        let (first, last) = (marked.from.0.min(marked.to.0), marked.from.0.max(marked.to.0));
        let parts: Vec<String> = (first..=last)
            .filter_map(|rank| {
                let doc = &self.cache.get(self.order.get(rank)?)?.doc;
                let (from, to) = marked.within(rank, doc.end())?;
                Some(doc.text_between(from, to))
            })
            .collect();
        let text = parts.join("\n\n");
        (!text.is_empty()).then_some(text)
    }

    /// Lets the mouse mark text in the block `key` (laid out already, drawn
    /// at `origin`, `size` large) and draws what is marked: a drag selects,
    /// on into the blocks it passes; a double click a word, a triple click
    /// the block.
    fn select(&mut self, p: &mut Painter, ui: &mut Ui, key: (usize, usize), origin: (f32, f32), size: (f32, f32)) {
        let rank = self.drawn;
        self.drawn += 1;
        if self.order.get(rank) != Some(&key) {
            self.order.truncate(rank);
            self.order.push(key);
        }
        self.mark_found(p, key, origin);
        // Measured out of sight: there is nothing to mark it by.
        if p.clip().w <= 0.0 {
            return;
        }
        let Some(doc) = self.cache.get_mut(&key).map(|cached| &mut cached.doc) else { return };
        let at = (ui.mouse.0 - origin.0, ui.mouse.1 - origin.1);
        let over = Rect::new(origin.0, origin.1, size.0, size.1).contains(ui.mouse) && ui.hovered(p.clip());
        if over {
            ui.cursor = CursorIcon::Text;
        }
        if ui.pressed
            && over
            && let Some(pos) = doc.hit(at.0, at.1)
        {
            let (from, to) = match ui.clicks {
                0 | 1 => (pos, pos),
                2 => {
                    let word = doc.word(pos);
                    ((pos.0, word.start), (pos.0, word.end))
                }
                _ => ((0, 0), doc.end()),
            };
            self.selection = Some(Marked { from: (rank, key, from), to: (rank, key, to) });
            self.selecting = ui.clicks < 2;
        }
        let Some(mut marked) = self.selection else { return };
        // A drag takes the end of what is marked to the block the mouse is level with: past the
        // view's edge, the block at that edge, which the view scrolls on from.
        let view = p.clip();
        let height = ui.mouse.1.min(view.bottom() - 1.0).max(view.y) - origin.1;
        if self.selecting
            && ui.down
            && (0.0..size.1).contains(&height)
            && let Some(pos) = doc.hit(at.0, height)
        {
            // Past the side of a code block that scrolls, it scrolls on; what is marked follows it.
            if doc.drag_code(pos, at.0, ui.dt) {
                ui.animating = true;
            }
            marked.to = (rank, key, pos);
            self.selection = Some(marked);
        }
        if let Some((from, to)) = marked.within(rank, doc.end()) {
            doc.mark_selection(from, to, p.theme.selection);
        }
    }

    /// Has the places a search found in the block `key` washed when it is
    /// drawn, at `origin`, next: call it for every block that shows text,
    /// in the order they are drawn, which is the order the matches are
    /// gone through in.
    fn mark_found(&mut self, p: &Painter, key: (usize, usize), origin: (f32, f32)) {
        if let Some(find) = &mut self.find
            && let Some(cached) = self.cache.get_mut(&key)
        {
            find.block(key, (&mut cached.doc, cached.len), origin, p.theme.accent);
        }
    }

    /// Draws the conversation in `area` and handles scrolling and clicks:
    /// the whole of it, or the subagent that is open in its place.
    pub fn draw(&mut self, p: &mut Painter, ui: &mut Ui, area: Rect, agent: Around, actions: &mut Vec<Action>) {
        let t = p.theme;
        if !self.loaded {
            p.label_centered("Opening…", theme::SMALL, area, t.text_faint);
            return;
        }
        self.drawn = 0;
        // Blocks moved under what was marked: it is let go rather than shown on other text.
        let moved = |(rank, key, _): Mark| self.order.get(rank) != Some(&key);
        if self.selection.is_some_and(|marked| moved(marked.from) || moved(marked.to)) {
            self.selection = None;
        }
        let doing = |todo: &Todo| if todo.doing.is_empty() { todo.subject.clone() } else { todo.doing.clone() };
        let active = self.busy.then(|| self.todos().iter().find(|todo| todo.state == TodoState::Active).map(doing));
        self.doing = active.flatten().unwrap_or_default();
        // The bar of a search floats over the conversation: what is under it is not hovered or clicked.
        let bar = self.find.as_mut().map(|find| {
            find.begin();
            Find::bar(area)
        });
        let under = ui.blocker;
        if under.is_none() {
            ui.blocker = bar;
        }
        // The entries are taken out while they are drawn: drawing needs the
        // layout cache, which lives beside them.
        let entries = std::mem::take(&mut self.session.entries);
        // Only an open subagent has its turn's calls looked up.
        let calls = if self.sub.is_some() { turn_agents(&entries, self.sub.as_deref()) } else { Vec::new() };
        let open = self.sub.as_deref().and_then(|sub| calls.iter().find(|call| call.id == sub).copied());
        if let Some(call) = open {
            let body = self.draw_bar(p, ui, area, call);
            let clip = p.push_clip(body);
            self.draw_sub(p, ui, body, call, agent, actions);
            p.set_clip(clip);
        } else {
            self.sub = None;
            self.draw_main(p, ui, area, &entries, agent, actions);
        }
        self.session.entries = entries;
        self.order.truncate(self.drawn);
        ui.blocker = under;
        if self.find.as_mut().is_some_and(|find| find.draw(p, ui, area)) {
            self.find = None;
            ui.animating = true;
        }
    }

    /// The conversation was drawn in `area`, scrolled by `offset`: a search
    /// brings the match it has in hand into view. `opened` on the frame the
    /// conversation is first shown, where the view goes there at once.
    fn show_found(&mut self, ui: &mut Ui, entries: &[Entry], (area, offset, opened): (Rect, f32, bool), main: bool) {
        let Some(find) = &mut self.find else { return };
        let (scroll, follow) =
            if main { (&mut self.scroll, &mut self.follow) } else { (&mut self.sub_scroll, &mut self.sub_follow) };
        let mut moved = find.end(scroll, area, offset);
        if !moved && main && self.find_first && find.pending() && !find.words().is_empty() {
            // Found in a message as it was written, not as it is shown: the message itself is shown.
            let words = find.words();
            let holds = |text: &str| text.to_lowercase().contains(&words);
            let said = |entry: &Entry| match entry {
                Entry::User { text, .. } | Entry::Summary { text } => holds(text),
                Entry::Reply(reply) => {
                    reply.blocks.iter().any(|block| matches!(block, Block::Text { text } if holds(text)))
                }
                Entry::Note { .. } => false,
            };
            if let Some(index) = entries.iter().position(said) {
                let above: f32 = self.seen.iter().take(index).filter_map(|seen| seen.height).sum();
                let tall = self.seen.get(index).and_then(|seen| seen.height).unwrap_or(0.0);
                scroll.reveal(above, above + 56.0 + tall.min(area.h - 56.0), area.h);
                moved = true;
            }
            find.settle();
        }
        if moved {
            (*follow, ui.animating) = (false, true);
            if opened {
                scroll.settle();
            }
            if !find.pending() {
                self.find_first = false;
            }
        }
    }

    /// Whether the conversation holds the subagent started by the call `id`, to open in its place.
    pub fn has_agent(&self, id: &str) -> bool {
        turn_agents(&self.session.entries, Some(id)).iter().any(|call| call.id == id)
    }

    /// Shows the subagent started by the call `id` in the conversation's place; `None` goes back to it.
    pub fn open_agent(&mut self, id: Option<String>) {
        self.sub_fresh = id.is_some();
        self.sub = id;
        self.sub_scroll.reset();
        (self.sub_follow, self.selection) = (true, None);
    }

    /// How far down the conversation's view is (`0..=1`), when it scrolls.
    #[cfg(test)]
    pub fn progress(&self) -> Option<f32> {
        self.scroll.progress()
    }

    /// How many tool calls' rows were worked out: those that came into view.
    #[cfg(test)]
    pub fn rows_read(&self) -> usize {
        self.rows.len()
    }

    /// Whether the conversation is shown: it was opened, and measured enough to be drawn at its end.
    #[cfg(test)]
    pub fn shown(&self) -> bool {
        self.loaded && !self.fresh
    }

    /// Whether every entry of the conversation was measured.
    #[cfg(test)]
    pub fn measured(&self) -> bool {
        self.seen.len() == self.session.entries.len() && self.seen.iter().all(|seen| seen.height.is_some())
    }

    /// Where the entry `index` begins under the top of the conversation's view, by what is known
    /// of the entries before it.
    #[cfg(test)]
    pub fn top_of(&self, index: usize) -> f32 {
        let above: f32 = self.seen.iter().take(index).filter_map(|seen| seen.height).sum();
        28.0 + above - self.scroll.position()
    }

    /// How far down the open subagent's view is (`0..=1`), when it scrolls.
    #[cfg(test)]
    pub fn sub_progress(&self) -> Option<f32> {
        self.sub_scroll.progress()
    }

    /// The session's subagents for the side panel's list, at most `most` of them: the same ones, in the
    /// same order, whatever is shown in the conversation's place. Only the latest turn's are read each
    /// time; those before it change with a call of the agent's own.
    pub fn subagents(&self, most: usize) -> Subagents {
        let entries = &self.session.entries;
        let start = turn_start(entries);
        let earlier = self.earlier_agents(start);
        let mut latest = Vec::new();
        calls_in(&entries[start..], &mut latest);
        let helps = |id: &str| self.helpers().iter().any(|working| working.id == id);
        let open = |id: &str| self.sub.as_deref() == Some(id);
        // Of an earlier turn only what its process says still is at work (see [`Thread::running`]).
        let runs = |agent: &Earlier| helps(&agent.id) || (self.working.is_some() && self.busy && agent.waits);
        let before = |agent: &Earlier, running: bool| Subagent {
            id: Rc::clone(&agent.id),
            label: Rc::clone(&agent.label),
            running,
            failed: agent.failed,
            open: open(&agent.id),
            opens: true,
        };
        let now = |call: &ToolUse, running: bool| Subagent {
            id: call.id.as_str().into(),
            label: self.brief(call).label().into(),
            running,
            failed: call.is_error,
            open: open(&call.id),
            opens: true,
        };
        // One sent to the background goes on after the turn, for as long as its process does.
        let latest: Vec<(&ToolUse, bool)> =
            latest.into_iter().map(|call| (call, self.running(call, self.busy || self.live))).collect();
        // At work, and the call that started it was not found: the messages may still be being read, or it is
        // one of a process before this and only the message that took it up again is known.
        let unknown = self.helpers().iter().filter(|working| {
            !latest.iter().any(|(call, _)| call.id == working.id)
                && !earlier.iter().any(|agent| *agent.id == *working.id)
        });
        let mut rows: Vec<Subagent> = unknown
            .map(|working| Subagent {
                id: working.id.as_str().into(),
                label: if working.label.is_empty() { "A subagent".into() } else { working.label.as_str().into() },
                running: true,
                failed: false,
                open: false,
                opens: false,
            })
            .collect();
        let count = rows.len() + earlier.len() + latest.len();
        rows.extend(earlier.iter().filter(|agent| runs(agent)).map(|agent| before(agent, true)));
        rows.extend(latest.iter().filter(|(_, running)| *running).map(|(call, _)| now(call, true)));
        let working = rows.len();
        rows.truncate(most);
        let ended = latest.iter().rev().filter(|(_, running)| !running).map(|(call, _)| now(call, false));
        let ended = ended.chain(earlier.iter().rev().filter(|agent| !runs(agent)).map(|agent| before(agent, false)));
        rows.extend(ended.take(most - rows.len()));
        Subagents { rows, count, working }
    }

    /// The subagents of the turns before the one that begins at `start`, in the order they were started:
    /// read again when a call of the agent's own came or was answered, not at every frame.
    fn earlier_agents(&self, start: usize) -> Rc<Vec<Earlier>> {
        let stamp = (self.listed, start);
        let mut kept = self.earlier.borrow_mut();
        match kept.as_ref() {
            Some((of, agents)) if *of == stamp => Rc::clone(agents),
            _ => {
                let mut calls = Vec::new();
                calls_in(&self.session.entries[..start], &mut calls);
                let read = |call: &ToolUse| Earlier {
                    id: call.id.as_str().into(),
                    label: self.brief(call).label().into(),
                    failed: call.is_error,
                    waits: call.output.is_none() && at_work(call),
                };
                let agents = Rc::new(calls.into_iter().map(read).collect::<Vec<_>>());
                *kept = Some((stamp, Rc::clone(&agents)));
                agents
            }
        }
    }

    /// The bar over an open subagent: the way back to the conversation,
    /// then which subagent this is and how it is doing. Returns what is
    /// left of `area` under it.
    fn draw_bar(&mut self, p: &mut Painter, ui: &mut Ui, area: Rect, call: &ToolUse) -> Rect {
        let t = p.theme;
        let strip = Rect::new(area.x, area.y, area.w, 40.0);
        let width = theme::COLUMN_WIDTH.min(area.w - 48.0);
        let x = area.x + ((area.w - width) * 0.5).round() - 8.0;
        let back = p.layout("Conversation", theme::SMALL, None);
        let chip = Rect::new(x, strip.y + 6.0, back.width() + 37.0, 28.0);
        let hovered = ui.hovered(chip);
        let hover = ui.anim(id("subagent-back"), f32::from(u8::from(hovered)));
        p.rect(chip, fade(t.hover, hover), theme::RADIUS_SM);
        let ink = mix(t.text_muted, t.text, hover);
        icon::draw(p, icon::CHEVRON_LEFT, (chip.x + 14.0, chip.y + 14.0), 14.0, ink);
        p.text(&back, chip.x + 26.0, chip.y + (chip.h - back.height()) * 0.5, ink);
        let mark = (chip.right() + 19.0, chip.y + 14.0);
        agent_mark(p, ui, mark, (self.running(call, self.busy), call.is_error), t.text_muted);
        let mut label = p.layout(self.brief(call).label(), theme::SMALL, None);
        label.truncate(p.fonts, (x + width + 16.0 - mark.0 - 11.0).max(0.0));
        p.text(&label, mark.0 + 11.0, chip.y + (chip.h - label.height()) * 0.5, t.text);
        p.rect(Rect::new(area.x, strip.bottom() - 1.0, area.w, 1.0), t.border, 0.0);
        if hovered {
            ui.cursor = CursorIcon::Pointer;
            if ui.clicked(chip) {
                // The conversation is back with the next frame.
                self.open_agent(None);
                ui.animating = true;
            }
        }
        Rect::new(area.x, strip.bottom(), area.w, area.h - strip.h)
    }

    /// A subagent's own conversation: what it was asked, what it said and
    /// did, and how it ended.
    fn draw_sub(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        area: Rect,
        call: &ToolUse,
        agent: Around,
        actions: &mut Vec<Action>,
    ) {
        let t = p.theme;
        let width = theme::COLUMN_WIDTH.min(area.w - 48.0);
        let x = area.x + ((area.w - width) * 0.5).round();
        let hovered = ui.hovered(area);
        if hovered && ui.scroll < 0.0 {
            self.sub_follow = false;
        }
        if self.selecting && ui.down && drag_past(ui, area) != 0.0 {
            self.sub_scroll.nudge(drag_past(ui, area));
            (self.sub_follow, ui.animating) = (false, true);
        }
        let offset = self.sub_scroll.update(ui, hovered);
        if ui.pressed && hovered {
            self.selection = None;
        }
        if !ui.down {
            self.selecting = false;
        }
        let top = area.y + 24.0 - offset;
        // The first frame only measures: like the conversation, it opens at its end, not its start.
        let hidden = self.sub_fresh.then(|| p.push_clip(Rect::new(area.x, area.y, 0.0, 0.0)));
        let base = SUB_KEYS | (id(&call.id) as usize >> 8);
        let (_, _, brief) = agent_brief(call);
        let mut y = top;
        if !brief.trim().is_empty() {
            y = self.draw_prompt(p, ui, ((base, BRIEF_KEY), &brief, &[], Sender::User), (x, y, width), actions);
        }
        let live = self.running(call, self.busy);
        y = self.draw_blocks(p, ui, ((base, None), &call.sub, live), (x, y, width), agent, actions);
        if live && call.sub.is_empty() {
            y = self.draw_working(p, ui, (x, y, width), agent.color);
        }
        if !call.activity.is_empty() {
            let ink = if call.is_error { t.danger } else { t.text_faint };
            p.label(&call.activity, theme::TINY, x, y + 4.0, ink);
            y += 28.0;
        }
        if let Some(clip) = hidden {
            p.set_clip(clip);
        }
        let content = y - top + 24.0 + 24.0;
        self.sub_scroll.finish(ui, content, area.h);
        if hovered && ui.scroll > 0.0 && self.sub_scroll.at_end() {
            self.sub_follow = true;
        }
        if self.sub_scroll.dragging() {
            // Dragged to the end, it follows the newest words again; anywhere else, it stays.
            self.sub_follow = self.sub_scroll.at_end();
        }
        let opened = std::mem::take(&mut self.sub_fresh);
        if opened {
            self.sub_scroll.jump_to_end();
            ui.animating = true;
        } else if live && self.sub_follow && !self.sub_scroll.at_end() {
            self.sub_scroll.follow_end();
            ui.animating = true;
        }
        self.show_found(ui, &[], (area, offset, opened), false);
        self.sub_scroll.bar(p, ui, area, content);
    }

    /// The whole conversation.
    fn draw_main(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        area: Rect,
        entries: &[Entry],
        agent: Around,
        actions: &mut Vec<Action>,
    ) {
        let width = theme::COLUMN_WIDTH.min(area.w - 48.0);
        let x = area.x + ((area.w - width) * 0.5).round();
        let hovered = ui.hovered(area);
        if hovered && ui.scroll < 0.0 {
            // Scrolling up lets go of the newest message.
            self.follow = false;
        }
        if self.selecting && ui.down && drag_past(ui, area) != 0.0 {
            self.scroll.nudge(drag_past(ui, area));
            (self.follow, ui.animating) = (false, true);
        }
        let offset = self.scroll.update(ui, hovered);
        // A press anywhere starts over; the block under it marks anew.
        if ui.pressed && ui.hovered(area) {
            self.selection = None;
        }
        if !ui.down {
            self.selecting = false;
        }
        let top = area.y + 28.0 - offset;
        // A conversation just opened only measures until it can be shown at its end, not its start.
        let nowhere = Rect::new(area.x, area.y, 0.0, 0.0);
        let hidden = self.fresh.then(|| p.push_clip(nowhere));
        let mut y = top;
        let last = entries.len().saturating_sub(1);
        // Half a view above and below counts as in view: it is laid out at once.
        let (above, below) = (area.y - area.h * 0.5, area.bottom() + area.h * 0.5);
        (self.deadline, self.behind) = (Some(Instant::now() + RELAYOUT_BUDGET), false);
        self.seen.resize_with(entries.len(), Seen::default);
        let fits = (width.to_bits(), p.scale.to_bits());
        // How much taller what was measured above the view turned out to be: the view goes down
        // with it, so that what is looked at stays where it is.
        let mut pushed = 0.0;
        // Something in view was placed by a guess, or by a height that is no longer its own.
        let mut guessed = false;
        // A lead's conversation shows what it did in its own way (`lead_page.rs`).
        if self.session.lead.is_none() {
            let (open, at) = (&self.open, (self.listed, self.busy));
            self.steps.begin(ui, entries, at, |block| open.contains(&block));
        }
        for (index, entry) in entries.iter().enumerate() {
            let live = self.busy && index == last;
            let ends = !live && !matches!(entries.get(index + 1), Some(Entry::Reply(_)));
            let weight = weight(entry, live, ends).wrapping_add(self.steps.stance(index) << 8);
            let seen = &self.seen[index];
            let guessed_at = || if self.steps.swallowed(index) { 0.0 } else { guess(entry) };
            let tall = seen.height.unwrap_or_else(guessed_at);
            let current = seen.height.is_some() && seen.fits == fits && seen.weight == weight;
            // Folded away with the steps around it, it is nothing, wherever that would be.
            if current && tall <= 0.0 && index != last {
                self.run_ends(index, y);
                continue;
            }
            // What is out of view is its height and nothing more: once it is measured, or while this
            // frame has no time left to measure it. The newest entry is the one that changes, and
            // a search goes through every block.
            let out = y + tall < above || y > below;
            if out && index != last && self.find.is_none() && (current || self.spent()) {
                self.behind |= !current;
                let marks = &seen.marks;
                if self.order.get(self.drawn..self.drawn + marks.len()) != Some(marks.as_slice()) {
                    self.order.truncate(self.drawn);
                    self.order.extend_from_slice(marks);
                }
                self.drawn += marks.len();
                y += tall;
                self.run_ends(index, y);
                continue;
            }
            // Measured out of sight above the view, it is not drawn: only how tall it is matters.
            let unseen = !current && y + tall <= area.y;
            guessed |= !current && !unseen;
            let clip = unseen.then(|| p.push_clip(nowhere));
            let (start, first) = (y, self.drawn);
            match entry {
                Entry::User { text, by: Sender::App, .. } => {
                    y = self.draw_news(p, ui, (index, text), (x, y, width));
                }
                Entry::User { text, files, by, .. } => {
                    y = self.draw_prompt(p, ui, ((index, 0), text, files, *by), (x, y, width), actions);
                }
                Entry::Reply(reply) => {
                    // Under the last reply of a run that is over: the files the run changed.
                    let touched = if ends { self.take_touched(index, entries) } else { None };
                    let files = touched.as_ref().map_or(&[][..], |(_, files)| files.as_slice());
                    let at = (index, &entries[..index]);
                    if !unseen {
                        self.word_steps(index, entries);
                    }
                    y = self.draw_reply(p, ui, (at, reply, live), (x, y, width), (agent, files), actions);
                    if let Some(touched) = touched {
                        self.touched.insert(index, touched);
                    }
                }
                Entry::Summary { .. } => {
                    y = divider(p, "Earlier messages were summarised to make room", (x, y, width)).0;
                }
                Entry::Note { text } => {
                    let (next, cut) = divider(p, text, (x, y, width));
                    if let Some(words) = cut.filter(|_| p.clip().contains(ui.mouse)) {
                        ui.tip(id(("note", index)), words, || Tip::text(note_told(text)));
                    }
                    y = next;
                }
            }
            if let Some(clip) = clip {
                p.set_clip(clip);
            }
            let height = y - start;
            if unseen {
                // It keeps its foot where it was: what is under it does not move.
                pushed += height - tall;
                y = start + tall;
            }
            let seen = &mut self.seen[index];
            (seen.height, seen.fits, seen.weight) = (Some(height), fits, weight);
            let marks = self.order.get(first..self.drawn).unwrap_or_default();
            if seen.marks != marks {
                seen.marks.clear();
                seen.marks.extend_from_slice(marks);
            }
        }
        self.deadline = None;
        let behind = std::mem::take(&mut self.behind);
        if behind {
            ui.animating = true;
        }
        // A turn that has not written anything yet still shows it is alive.
        if self.busy && !matches!(entries.last(), Some(Entry::Reply(reply)) if !reply.blocks.is_empty()) {
            // Between two steps of a run that is folded, it is what stands under its line.
            if self.steps.goes_on() {
                self.draw_working(p, ui, (x + steps::INDENT, y + 1.0, width - steps::INDENT), agent.color);
                y += steps::LINE + steps::AFTER;
            } else {
                y = self.draw_working(p, ui, (x, y, width), agent.color);
            }
        } else if !self.busy
            && let [first, more @ ..] = self.helpers()
        {
            // Its last words are not the end of it: who goes on is said under them.
            let label = match (more.len(), first.label.as_str()) {
                (0, "") => "A subagent is working".to_owned(),
                (0, what) => format!("A subagent is working: {what}"),
                (more, _) => format!("{} subagents are working", more + 1),
            };
            y = draw_alive(p, ui, (x, y, width), agent.color, &label);
        }

        if let Some(clip) = hidden {
            p.set_clip(clip);
        }
        let content = y - top + pushed + 28.0 + 24.0;
        self.scroll.shift(pushed);
        self.scroll.finish(ui, content, area.h);
        if hovered && ui.scroll > 0.0 && self.scroll.at_end() {
            self.follow = true;
        }
        if self.scroll.dragging() {
            // Dragged to the end, it follows the newest message again; anywhere else, it stays.
            self.follow = self.scroll.at_end();
        }
        self.keep_turned(ui, (top, area.h));
        let opened = self.fresh;
        if opened {
            self.scroll.jump_to_end();
            // It is shown with the next frame once all of it is measured, or once a frame placed
            // what is in view by nothing but heights that were measured before.
            self.opening = self.opening.saturating_add(1);
            self.fresh = behind && guessed && self.opening < 12;
            ui.animating = true;
        } else if self.follow && !self.scroll.at_end() {
            // What was just written is brought into view.
            self.scroll.follow_end();
            // A busy session alone does not ask for every frame: what shows it works is drawn at a
            // gentler rate (`App::frame`), where every refresh of a fast screen would cost for nothing.
            ui.animating = true;
        }
        self.show_found(ui, entries, (area, offset, opened), true);
        self.scroll.bar(p, ui, area, content);
    }

    /// The user opened or folded what is drawn at `key` with its top at `y`: the block itself, or the
    /// `line` of the run of steps that begins there.
    fn turn(&mut self, key: (usize, usize), line: bool, y: f32) {
        self.turned = Some(Turned { key, line, top: y, bottom: y, frames: 0 });
    }

    /// Opens the block at `key`, drawn with its top at `y`, or folds it.
    fn toggle(&mut self, key: (usize, usize), y: f32) {
        if !self.open.remove(&key) {
            self.open.insert(key);
        }
        self.turn(key, false, y);
    }

    /// What is at `key` was drawn from `top` to `bottom`: known of what was just opened.
    fn drew(&mut self, key: (usize, usize), line: bool, top: Option<f32>, bottom: f32) {
        if let Some(turned) = self.turned.as_mut().filter(|turned| turned.key == key && turned.line == line) {
            (turned.top, turned.bottom) = (top.unwrap_or(turned.top), bottom);
        }
    }

    /// The entry `index`, which was not drawn, ends at `y`: so does a run that was just opened and ends in it.
    fn run_ends(&mut self, index: usize, y: f32) {
        if let Some(turned) = self.turned.filter(|turned| turned.line)
            && self.steps.run(turned.key).is_some_and(|run| run.last.0 == index)
        {
            self.drew(turned.key, true, None, y);
        }
    }

    /// Keeps what the user just opened in view, whatever comes under it: all of it where it fits, and its
    /// top always, rather than the end of the conversation. Once it is at rest the view follows the newest
    /// message again if it is at its end. `top` is where the conversation begins on screen, `view` how much
    /// of it shows.
    fn keep_turned(&mut self, ui: &mut Ui, (top, view): (f32, f32)) {
        let Some(mut turned) = self.turned.take() else { return };
        if ui.scroll != 0.0 || self.scroll.dragging() {
            return;
        }
        self.scroll.reveal(turned.top - top - 12.0, turned.bottom - top + 24.0, view);
        turned.frames = turned.frames.saturating_add(1);
        // The frame of the click drew it as it was.
        if turned.frames < 3 || (turned.line && self.steps.moves(turned.key)) {
            self.follow = false;
            self.turned = Some(turned);
            ui.animating = true;
        } else {
            self.follow = self.scroll.at_end();
        }
    }

    /// The user's message: what they sent along (pictures as thumbnails, a
    /// click on one opens it whole; other files as pills), then their words
    /// in a bubble, all on the right. Returns where it ends.
    fn draw_prompt(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (key, text, files, by): ((usize, usize), &str, &[String], Sender),
        (x, mut y, width): (f32, f32, f32),
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        let right = x + width;
        // The lead's words are not the user's: it is said over them, and they stand in an outline.
        let from_lead = by == Sender::Lead;
        if from_lead {
            let who = p.layout("Your lead", theme::TINY, None);
            p.text(&who, right - who.width() - 4.0, y, t.text_faint);
            icon::draw(p, icon::LEAD, (right - who.width() - 15.0, y + who.height() * 0.5), 12.0, t.text_faint);
            y += who.height() + 5.0;
        }
        let (pictures, others): (Vec<&String>, Vec<&String>) =
            files.iter().partition(|file| media_type(file).is_some());
        let (wide, tall, gap) = (136.0, 98.0, 8.0);
        let across = ((width * BUBBLE_SHARE + gap) / (wide + gap)).floor().max(1.0) as usize;
        for row in pictures.chunks(across) {
            let mut left = right - row.len() as f32 * (wide + gap) + gap;
            for file in row {
                let frame = Rect::new(left, y, wide, tall);
                if !matches!(p.image(file, frame, theme::RADIUS), Lookup::Ready(_)) {
                    p.bordered(frame, t.surface, theme::RADIUS, 1.0, t.border);
                    icon::draw(p, icon::IMAGE, (frame.x + wide * 0.5, frame.y + tall * 0.5), 18.0, t.text_faint);
                } else if ui.hovered(frame) && p.clip().contains(ui.mouse) {
                    ui.cursor = CursorIcon::Pointer;
                    if ui.clicked(frame) {
                        self.clicked_picture = Some((*file).clone());
                    }
                }
                left += wide + gap;
            }
            y += tall + gap;
        }
        if !others.is_empty() {
            let mut left = right;
            for file in others.iter().rev() {
                let mut name = p.layout(folder_name(file), theme::TINY, None);
                name.truncate(p.fonts, 190.0);
                let pill = Rect::new(left - name.width() - 36.0, y, name.width() + 36.0, 26.0);
                p.bordered(pill, t.bg, 13.0, 1.0, t.border_strong);
                icon::draw(p, icon::FILE, (pill.x + 15.0, pill.y + 13.0), 12.0, t.text_faint);
                p.text(&name, pill.x + 26.0, pill.y + (pill.h - name.height()) * 0.5, t.text_muted);
                left = pill.x - 6.0;
            }
            y += 26.0 + gap;
        }
        if text.trim().is_empty() {
            return y + 14.0;
        }
        let pad = (14.0, 10.0);
        let max = (width * BUBBLE_SHARE - 2.0 * pad.0).round();
        // The user's words are shown as they typed them; an agent's, as in its replies.
        let doc = if from_lead {
            self.markdown(p, key, text, max, INK_TEXT)
        } else {
            self.plain(p, key, text, theme::BODY, max)
        };
        // A bubble is as wide as its words; one that holds more than words, as wide as it may be.
        let words = doc.texts.iter().map(|piece| piece.x + piece.layout.width()).fold(0.0, f32::max);
        let (text_w, height) = (if doc.decos.is_empty() { words.min(max) } else { max }, doc.height);
        // A brief is long, and written for the agent: it shows its start until it is opened.
        let folds = from_lead && height > BRIEF_FOLD + 60.0;
        let folded = folds && !self.open.contains(&key) && self.find.is_none();
        let (height, foot) = (if folded { BRIEF_FOLD } else { height }, if folds { 26.0 } else { 0.0 });
        let bubble = Rect::new(right - text_w - 2.0 * pad.0, y, text_w + 2.0 * pad.0, height + 2.0 * pad.1 + foot);
        // On a light canvas the surface is the canvas: the panel sets the bubble apart.
        let fill = if t.is_light() { t.panel } else { t.surface };
        if from_lead {
            p.bordered(bubble, fade(fill, 0.35), theme::RADIUS_LG, 1.0, t.border_strong);
        } else {
            p.rect(bubble, t.bubble(), theme::RADIUS_LG);
        }
        let origin = (bubble.x + pad.0, bubble.y + pad.1);
        let clip = folded.then(|| p.push_clip(Rect::new(bubble.x, origin.1 - 2.0, bubble.w, height + 2.0)));
        self.select(p, ui, key, origin, (text_w, height));
        self.draw_doc(p, ui, key, (origin, p.theme.text), actions);
        if let Some(clip) = clip {
            p.set_clip(clip);
        }
        if folds {
            let words = p.layout(if folded { "Show all of it" } else { "Show less" }, theme::TINY, None);
            let at = Rect::new(bubble.x, bubble.bottom() - 34.0, bubble.w, 34.0);
            let hovered = ui.hovered(at) && p.clip().contains(ui.mouse);
            let hover = ui.anim(id(("brief-fold", key)), f32::from(u8::from(hovered)));
            p.text(&words, origin.0, bubble.bottom() - 26.0, mix(t.text_faint, t.text, hover));
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(at) && !self.open.remove(&key) {
                    self.open.insert(key);
                }
            }
        }
        // Beside a message of the conversation itself, while the mouse is on its row: fork before it.
        let view = p.clip();
        if key.0 & SUB_KEYS == 0 && bubble.bottom() > view.y && bubble.y < view.bottom() && view.w > 0.0 {
            let row = Rect::new(x, bubble.y, width, bubble.h);
            let near = ui.anim(id(("prompt-row", key.0)), f32::from(u8::from(ui.hovered(row))));
            let fork = Rect::new(bubble.x - 30.0, bubble.y + ((bubble.h.min(40.0) - 24.0) * 0.5).round(), 24.0, 24.0);
            if near > 0.01 {
                if quiet_button(p, ui, fork, icon::FORK, near) {
                    self.clicked_fork = Some(Cut::Before(key.0));
                }
                ui.tip(id(("fork-before", key.0)), fork, || Tip::text("Fork here and write it again"));
            }
        }
        bubble.bottom() + 22.0
    }

    /// Draws the words `key`, laid out already, at `origin` in `ink`, and does what is clicked in them.
    fn draw_doc(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        key: (usize, usize),
        (origin, ink): ((f32, f32), Color),
        actions: &mut Vec<Action>,
    ) {
        let copied = self.copied.filter(|(k, _, at)| *k == key && ui.time - at < 1.5).map(|(_, code, _)| code);
        let Some(cached) = self.cache.get_mut(&key) else { return };
        let event = cached.doc.draw(p, ui, origin, ink, true, copied);
        if let Some(code) = event.copy_code
            && let Some(source) = cached.doc.code(code)
        {
            actions.push(Action::Copy(source.to_owned()));
            self.copied = Some((key, code, ui.time));
        }
        if let Some(link) = event.open_link {
            self.open_link(link, actions);
        }
        if let Some(picture) = event.open_picture {
            self.clicked_picture = Some(picture);
        }
        if event.open_diagram.is_some() {
            self.clicked_diagram = event.open_diagram;
        }
    }

    /// The pulse shown while the agent has not written anything yet.
    fn draw_working(&self, p: &mut Painter, ui: &Ui, at: (f32, f32, f32), color: Color) -> f32 {
        let seconds = self.started.map_or(0, |started| started.elapsed().as_secs());
        // What the engine says it is doing, else the task in hand, else how long it has been.
        let label = match (self.status.as_str(), self.doing.as_str()) {
            ("", "") if seconds >= 3 => format!("{seconds}s"),
            ("", doing) => doing.to_owned(),
            (status, _) => status.to_owned(),
        };
        draw_alive(p, ui, at, color, &label)
    }

    /// One response of the agent. Returns where it ends.
    fn draw_reply(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        ((index, before), reply, live): ((usize, &[Entry]), &Reply, bool),
        (x, y, width): (f32, f32, f32),
        (agent, files): (Around, &[FileCount]),
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        let at = (index, Some(before));
        let mut y = self.draw_blocks(p, ui, (at, &reply.blocks, live), (x, y, width), agent, actions);
        let trouble = reply.trouble();
        if !trouble.is_empty() {
            let problem = p.layout(trouble, theme::SMALL, Some(width - 28.0));
            icon::draw(p, icon::ALERT, (x + 8.0, y + 9.0), 14.0, t.danger);
            p.text(&problem, x + 24.0, y, t.danger);
            y += problem.height() + 12.0;
        }
        if !files.is_empty() {
            y = self.draw_touched(p, ui, (index, files), (x, y, width));
        }
        if !live {
            y = self.draw_footer(p, ui, (index, reply), (x, y, width), actions);
        }
        // Steps that go on in the next reply are parted by nothing.
        if self.steps.joined(index) { y } else { y + steps::AFTER }
    }

    /// The replies of the run that ends with the reply at `index`: the
    /// replies that follow each other there, with nothing else between.
    fn run(entries: &[Entry], index: usize) -> impl Iterator<Item = &Reply> {
        fn reply(entry: &Entry) -> Option<&Reply> {
            if let Entry::Reply(reply) = entry { Some(reply) } else { None }
        }
        let before = entries.get(..index).unwrap_or_default();
        let start = index - before.iter().rev().take_while(|entry| reply(entry).is_some()).count();
        entries.get(start..=index).unwrap_or_default().iter().filter_map(reply)
    }

    /// The files the run that ends with the reply at `index` changed, with
    /// the weight of the calls they were gathered from: taken out of where
    /// they are kept (to be put back once drawn), gathered again when those
    /// calls changed. `None` for a run that changed no file.
    fn take_touched(&mut self, index: usize, entries: &[Entry]) -> Option<Gathered> {
        let weight: usize = Self::run(entries, index).map(|reply| change::weight(&reply.blocks)).sum();
        if weight == 0 {
            return None;
        }
        let kept = self.touched.remove(&index).filter(|(of, _)| *of == weight);
        let (_, files) = kept.unwrap_or_else(|| {
            let calls = Self::run(entries, index).flat_map(|reply| change::calls(&reply.blocks));
            let files = change::touched(calls).into_iter().map(|file| (file.path, file.added, file.removed));
            (weight, files.collect())
        });
        Some((weight, files)).filter(|(_, files)| !files.is_empty())
    }

    /// The calls of the last turn that changed a file.
    pub fn last_calls(&self) -> Vec<&ToolUse> {
        let turn = self.session.entries.get(self.began..).unwrap_or_default();
        let replies = turn.iter().filter_map(|entry| if let Entry::Reply(reply) = entry { Some(reply) } else { None });
        replies.flat_map(|reply| change::calls(&reply.blocks)).collect()
    }

    /// What the run that ends with the reply at `index` did to the file
    /// `path`, as its own edits say.
    pub fn run_change(&self, index: usize, path: &str) -> Option<change::Touched> {
        let calls = Self::run(&self.session.entries, index).flat_map(|reply| change::calls(&reply.blocks));
        change::touched(calls).into_iter().find(|file| file.path == path)
    }

    /// The files a run of replies changed, under it: each by its name with
    /// the lines added to it and removed from it, a click on one showing
    /// what the run did to it. Past [`TOUCHED_SHOWN`] the rest is counted,
    /// and listed under the mouse. Returns where they end.
    fn draw_touched(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (index, files): (usize, &[FileCount]),
        (x, y, width): (f32, f32, f32),
    ) -> f32 {
        let t = p.theme;
        icon::draw(p, icon::PEN, (x + 7.0, y + 12.0), 13.0, t.text_faint);
        let (start, right) = (x + 20.0, x + width);
        let (mut left, mut top) = (start, y);
        for (path, added, removed) in files.iter().take(TOUCHED_SHOWN) {
            let mut name = p.layout(folder_name(path), theme::SMALL, None);
            name.truncate(p.fonts, 220.0);
            let counted: f32 = [(*added, '+'), (*removed, '−')]
                .iter()
                .filter(|(count, _)| *count > 0)
                .map(|(count, sign)| p.layout(&format!("{sign}{count}"), theme::TINY, None).width() + 6.0)
                .sum();
            let wide = name.width() + counted + 18.0;
            if left + wide > right && left > start {
                (left, top) = (start, top + 26.0);
            }
            let chip = Rect::new(left, top, wide, 24.0);
            let hovered = ui.hovered(chip) && p.clip().contains(ui.mouse);
            let hover = ui.anim(id(("touched", index, path)), f32::from(u8::from(hovered)));
            p.rect(chip, fade(t.hover, hover), theme::RADIUS_SM);
            let top = chip.y + (chip.h - name.height()) * 0.5;
            p.text(&name, chip.x + 8.0, top, mix(t.text_muted, t.text, hover));
            super::panel::counts(p, (*added, *removed), chip.right() - 8.0, (&name, top));
            ui.tip(id(("touched-path", index, path)), chip, || Tip::text(path.clone()));
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(chip) {
                    self.clicked_change = Some((index, path.clone()));
                }
            }
            left = chip.right() + 4.0;
        }
        if let Some(rest) = files.get(TOUCHED_SHOWN..).filter(|rest| !rest.is_empty()) {
            let more = p.layout(&format!("and {} more", rest.len()), theme::SMALL, None);
            if left + more.width() + 16.0 > right && left > start {
                (left, top) = (start, top + 26.0);
            }
            let label = Rect::new(left, top, more.width() + 16.0, 24.0);
            p.text(&more, label.x + 8.0, label.y + (label.h - more.height()) * 0.5, t.text_faint);
            let listed = |(path, added, removed): &FileCount| {
                let counts = match (added, removed) {
                    (added, 0) => format!("+{added}"),
                    (0, removed) => format!("−{removed}"),
                    (added, removed) => format!("+{added} −{removed}"),
                };
                tip::Row::new(folder_name(path), counts)
            };
            ui.tip(id(("touched-more", index)), label, || Tip {
                rows: rest.iter().map(listed).collect(),
                ..Tip::default()
            });
        }
        top + 24.0 + 10.0
    }

    /// The pieces of a reply, or of what a subagent said and did; `base`
    /// is the first half of their layout keys, and `before` the entries of
    /// the conversation before a reply (a subagent's pieces have none).
    /// Returns where they end.
    fn draw_blocks(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        ((base, before), blocks, live): (Base, &[Block], bool),
        (x, mut y, width): (f32, f32, f32),
        agent: Around,
        actions: &mut Vec<Action>,
    ) -> f32 {
        let last_block = blocks.len().saturating_sub(1);
        // A lead's calls show together, several pieces at once (`lead_page.rs`).
        let told = before.filter(|_| self.session.lead.is_some()).map(|before| Told { base, before, blocks, live });
        let mut drawn = 0;
        for (b, block) in blocks.iter().enumerate() {
            if b < drawn {
                continue;
            }
            if let Some(told) = told
                && let Some((next, end)) = self.draw_led(p, ui, (told, b), (x, y, width), agent)
            {
                (drawn, y) = (next, end);
                continue;
            }
            let key = (base, b);
            let writing = live && b == last_block;
            // Of a run of steps only its line shows, or more of it while it opens (`steps.rs`).
            if let Some(fold) = before.and_then(|_| self.steps.fold(key)) {
                let column = (x, width);
                if let Some(line) = fold.line {
                    y = self.draw_steps(p, ui, key, (x, y, width), line);
                }
                if fold.shows > 0.0 {
                    let (since, top) = (p.here(), y);
                    let place = (x + fold.indent, y, width - fold.indent);
                    y = match block {
                        Block::Thinking { text } => self.draw_thinking(p, ui, (key, text, writing), place, actions),
                        Block::Tool(call) => self.draw_tool(p, ui, (key, call, live), place, agent),
                        Block::Text { .. } => y,
                    };
                    y = unfold(p, since, fold, column, (top, y));
                }
                if let Block::Tool(call) = block
                    && let Some(event) = self.pull(key, call, before.map(|before| (before, &blocks[..b])))
                {
                    y = Self::draw_pull(p, ui, (key, &event), (x, y, width), actions);
                }
                // What comes after a run in the same reply stands as far from it as another reply would.
                let more = |block: &Block| words(block).is_none_or(|text| !text.trim().is_empty());
                if fold.ends && blocks[b + 1..].iter().any(more) {
                    y += steps::AFTER;
                }
                if fold.ends
                    && let Some(turned) = self.turned.filter(|turned| turned.line)
                    && self.steps.run(key).is_some_and(|run| run.first == turned.key)
                {
                    self.drew(turned.key, true, None, y);
                }
                continue;
            }
            match block {
                Block::Text { text } if text.trim().is_empty() => {}
                Block::Text { text } => {
                    let height = self.markdown(p, key, text, width, INK_TEXT).height;
                    self.select(p, ui, key, (x, y), (width, height));
                    self.draw_doc(p, ui, key, ((x, y), p.theme.text), actions);
                    y += height + 14.0;
                }
                Block::Thinking { text } => {
                    y = self.draw_thinking(p, ui, (key, text, writing), (x, y, width), actions);
                }
                Block::Tool(call) if is_agent(call) => {
                    y = self.draw_agent(p, ui, (key, call, live), (x, y, width), agent.color);
                }
                Block::Tool(call) => {
                    y = self.draw_tool(p, ui, (key, call, live), (x, y, width), agent);
                    // What it did to a pull request shows as a card of its own.
                    if let Some(event) = self.pull(key, call, before.map(|before| (before, &blocks[..b]))) {
                        y = Self::draw_pull(p, ui, (key, &event), (x, y, width), actions);
                    }
                }
            }
        }
        if live && blocks.last().is_some_and(|block| matches!(block, Block::Tool(call) if call.output.is_some())) {
            // Between a tool's result and the agent's next words; in a run that is folded, under its line,
            // in the place of the step it was on.
            if before.is_some() && self.steps.goes_on() {
                self.draw_working(p, ui, (x + steps::INDENT, y + 1.0, width - steps::INDENT), agent.color);
                y += steps::LINE;
            } else {
                y = self.draw_working(p, ui, (x, y + 2.0, width), agent.color);
            }
        }
        y
    }

    /// Words the lines of the runs of steps that begin in the entry `index`: once, as they come into view.
    fn word_steps(&mut self, index: usize, entries: &[Entry]) {
        for (first, last, goes_on) in self.steps.unsaid(index) {
            let mut said = Said::default();
            let mut done = Vec::new();
            for (at, call) in steps::calls(entries, first, last) {
                // One that is running shows under the line, and one the user said no to did nothing.
                if call.denied || (goes_on && call.output.is_none()) {
                    continue;
                }
                let glyph = tool_icon(&call.name);
                if glyph == icon::PEN
                    && !call.is_error
                    && let Some((added, removed)) = self.row(at, call).changed
                {
                    said.sum = (said.sum.0.saturating_add(added), said.sum.1.saturating_add(removed));
                }
                done.push(glyph);
            }
            said.words = steps::told(done.into_iter());
            self.steps.say(first, said);
        }
    }

    /// The line of the run of steps that begins at `first`: what was done, the lines it changed, and how
    /// many steps failed. A click opens it to its steps, or folds it. `shows` is how far it is there: it
    /// grows as a run gets long enough for one. Returns where it ends.
    fn draw_steps(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        first: steps::At,
        (x, y, width): (f32, f32, f32),
        shows: f32,
    ) -> f32 {
        let t = p.theme;
        let end = y + steps::LINE * shows;
        let row = Rect::new(x - 8.0, y - 3.0, width + 16.0, steps::LINE);
        // Out of sight, it is its height and nothing more.
        let view = p.clip();
        if row.bottom() < view.y || row.y > view.bottom() || view.w <= 0.0 {
            return end;
        }
        let Some(run) = self.steps.run(first) else { return end };
        let (failed, refused) = (run.failed, run.refused);
        let said = run.said.clone().unwrap_or_default();
        self.drew(first, true, Some(y), end);
        let since = p.here();
        let hovered = ui.hovered(row) && view.contains(ui.mouse);
        let hover = ui.anim(id(("steps", first)), f32::from(u8::from(hovered)));
        p.rect(row, fade(t.hover, hover * 0.8), theme::RADIUS_SM);
        let mid = y + 11.0;
        let ink = mix(t.text_faint, t.text_muted, hover);
        let open = self.steps.share(first);
        for (glyph, alpha) in [(icon::CHEVRON_RIGHT, 1.0 - open), (icon::CHEVRON_DOWN, open)] {
            if alpha > 0.0 {
                icon::draw(p, glyph, (x + 7.0, mid), 14.0, fade(ink, alpha));
            }
        }
        let mut words = p.layout(&said.words, theme::SMALL, None);
        let top = mid - words.height() * 0.5;
        // At its right, how many went wrong, then the lines it changed.
        let mut right = x + width;
        for (count, what, ink) in [(failed, "failed", t.danger), (refused, "not run", t.text_faint)] {
            if count > 0 {
                let note = p.layout(&format!("{count} {what}"), theme::TINY, None);
                right -= note.width();
                p.text(&note, right, note.top_beside(&words, top), ink);
                right -= 10.0;
            }
        }
        right = super::panel::counts(p, said.sum, right, (&words, top));
        words.truncate(p.fonts, (right - 10.0 - x - 22.0).max(0.0));
        p.text(&words, x + 22.0, top, mix(t.text_muted, t.text, hover));
        p.fade_since(since, shows);
        if hovered {
            ui.cursor = CursorIcon::Pointer;
            if ui.clicked(row) {
                self.steps.turn(ui, first);
                self.turn(first, true, y);
            }
        }
        end
    }

    /// A subagent, as a card in the conversation: its kind, what it was
    /// started for, and what it is doing now or how it ended. A click opens
    /// it in the conversation's place.
    fn draw_agent(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (key, call, live): ((usize, usize), &ToolUse, bool),
        (x, y, width): (f32, f32, f32),
        color: Color,
    ) -> f32 {
        let t = p.theme;
        let card = Rect::new(x - 8.0, y - 1.0, width + 16.0, 52.0);
        // Out of sight, a card is its height and nothing more.
        let view = p.clip();
        if card.bottom() < view.y || card.y > view.bottom() || view.w <= 0.0 {
            return card.bottom() + 11.0;
        }
        let brief = self.brief(call);
        let hovered = ui.hovered(card) && view.contains(ui.mouse);
        let hover = ui.anim(id(("agent-call", key)), f32::from(u8::from(hovered)));
        p.rect(card, mix(card_ground(&t), t.hover, hover), theme::RADIUS);
        icon::draw(p, icon::BOT, (card.x + 23.0, card.y + 26.0), 16.0, mix(t.text_muted, t.text, hover));
        let name_w = p.label(&brief.kind, theme::LABEL, card.x + 44.0, card.y + 9.0, t.text);
        let mut about = p.layout(&brief.description, theme::SMALL, None);
        about.truncate(p.fonts, (card.w - name_w - 104.0).max(0.0));
        p.text(&about, card.x + 44.0 + name_w + 10.0, card.y + 9.0, t.text_muted);
        let running = self.running(call, live);
        let doing = match (call.activity.as_str(), running, &call.output) {
            ("", true, _) => "Working…",
            ("", false, Some(_)) => "Done",
            ("", false, None) => "Stopped",
            (activity, ..) => activity,
        };
        let mut activity = p.layout(doing, theme::TINY, None);
        activity.truncate(p.fonts, card.w - 96.0);
        p.text(&activity, card.x + 44.0, card.y + 30.0, if call.is_error { t.danger } else { t.text_faint });
        let state = (card.right() - 21.0, card.y + 26.0);
        if running {
            spinner(p, ui, state, color);
        } else if call.is_error {
            icon::draw(p, icon::ALERT, state, 14.0, t.danger);
        } else {
            icon::draw(p, icon::CHEVRON_RIGHT, state, 14.0, mix(t.text_faint, t.text, hover));
        }
        if hovered {
            ui.cursor = CursorIcon::Pointer;
            if ui.clicked(card) {
                self.open_agent(Some(call.id.clone()));
                ui.animating = true;
            }
        }
        card.bottom() + 11.0
    }

    /// What a tool call did to a pull request, as a card under the call's
    /// row: its title, where it is and how the call left it, in the colour
    /// of that (green opened, purple merged, red closed). A click opens its
    /// page in the browser.
    fn draw_pull(
        p: &mut Painter,
        ui: &mut Ui,
        (key, event): ((usize, usize), &PullEvent),
        (x, y, width): (f32, f32, f32),
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        let card = Rect::new(x - 8.0, y + 2.0, width + 16.0, 52.0);
        // Out of sight, a card is its height and nothing more.
        let view = p.clip();
        if card.bottom() < view.y || card.y > view.bottom() || view.w <= 0.0 {
            return card.bottom() + 12.0;
        }
        let (glyph, ink) = super::panel::pull_mark(&t, event.state);
        let linked = !event.url.is_empty();
        let hovered = linked && ui.hovered(card) && view.contains(ui.mouse);
        let hover = ui.anim(id(("pull-card", key)), f32::from(u8::from(hovered)));
        p.rect(
            card,
            mix(mix(card_ground(&t), t.hover, hover), ink, if t.is_light() { 0.04 } else { 0.06 }),
            theme::RADIUS,
        );
        let badge = Rect::new(card.x + 11.0, card.y + 11.0, 30.0, 30.0);
        p.rect(badge, fade(ink, 0.13), 8.0);
        icon::draw(p, glyph, (badge.x + 15.0, badge.y + 15.0), 15.0, ink);
        let left = badge.right() + 12.0;
        let room = (card.right() - left - if linked { 44.0 } else { 14.0 }).max(0.0);
        let title = match (event.title.as_str(), event.number) {
            ("", 0) => "Pull request".to_owned(),
            ("", number) => format!("Pull request #{number}"),
            (title, _) => title.to_owned(),
        };
        let mut title = p.layout(&title, theme::LABEL, None);
        title.truncate(p.fonts, room);
        p.text(&title, left, card.y + 9.0, t.text);
        let state = match event.state {
            PullState::Open => "Opened",
            PullState::Draft => "Opened as a draft",
            PullState::Merged => "Merged",
            PullState::Closed => "Closed",
        };
        let state_w = p.label(state, theme::TINY, left, card.y + 30.0, mix(ink, t.text_muted, 0.25));
        // Where it is: its repository and number, as far as the call said, or the branch it named.
        let mut place = event.repo.clone();
        let gap = if place.is_empty() { "" } else { " " };
        if event.number > 0 && !event.title.is_empty() {
            let _ = write!(place, "{gap}#{}", event.number);
        } else if let Some(branch) = event.branch() {
            let _ = write!(place, "{gap}{branch}");
        }
        if !place.is_empty() {
            let mut place = p.layout(&format!("·  {place}"), theme::TINY, None);
            place.truncate(p.fonts, (room - state_w - 8.0).max(0.0));
            p.text(&place, left + state_w + 8.0, card.y + 30.0, t.text_faint);
        }
        if linked {
            let out = (card.right() - 21.0, card.y + 26.0);
            icon::draw(p, icon::ARROW_OUT, out, 14.0, mix(t.text_faint, t.text, hover));
            ui.tip(id(("pull-page", key)), card, || Tip::text(event.url.clone()));
        }
        if hovered {
            ui.cursor = CursorIcon::Pointer;
            if ui.clicked(card) {
                actions.push(Action::OpenLink(event.url.clone()));
            }
        }
        card.bottom() + 12.0
    }

    /// Under a finished reply: a copy button, a button that forks the
    /// conversation there, and its model and tokens, all faint until the
    /// mouse comes near.
    fn draw_footer(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (index, reply): (usize, &Reply),
        (x, y, width): (f32, f32, f32),
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        if reply.blocks.iter().filter_map(words).all(|text| text.trim().is_empty()) {
            return y;
        }
        let row = Rect::new(x - 6.0, y - 4.0, width + 12.0, 26.0);
        // Out of sight, it is its height and nothing more.
        let view = p.clip();
        let tall = if self.session.lead.is_some() { 12.0 } else { 24.0 };
        if row.bottom() < view.y || row.y > view.bottom() || view.w <= 0.0 {
            return y + tall;
        }
        let near = ui.anim(id(("reply-footer", index)), f32::from(u8::from(ui.hovered(row))));
        // A lead answers news all day: under what it says, the buttons show once the mouse comes near.
        let shown = if self.session.lead.is_some() { near } else { 0.35 + 0.65 * near };
        let copy = Rect::new(x - 5.0, y - 3.0, 24.0, 24.0);
        if quiet_button(p, ui, copy, icon::COPY, shown) {
            // What it said is put together when it is asked for, not at every frame.
            actions.push(Action::Copy(reply.blocks.iter().filter_map(words).collect::<Vec<_>>().join("\n\n")));
        }
        let fork = Rect::new(copy.right(), copy.y, 24.0, 24.0);
        if quiet_button(p, ui, fork, icon::FORK, shown) {
            self.clicked_fork = Some(Cut::After(index));
        }
        ui.tip(id(("fork-after", index)), fork, || Tip::text("Fork from here"));
        // What every request made for it used: for a whole turn, each of its steps.
        let used = reply.used();
        let tokens = used.input_tokens.saturating_add(used.output_tokens);
        if tokens > 0 {
            let mut caption = reply.model.clone();
            if !caption.is_empty() {
                caption.push_str(" · ");
            }
            let _ = write!(caption, "{} in, {} out", used.input_tokens, used.output_tokens);
            if used.cached_tokens > 0 {
                let share = used.cached_tokens * 100 / used.input_tokens.max(1);
                let _ = write!(caption, " · {share}% cached");
            }
            if reply.cost > 0.0 {
                let _ = write!(caption, " · ${:.3}", reply.cost);
            }
            p.label(&caption, theme::TINY, fork.right() + 6.0, y + 2.0, fade(t.text_faint, near));
        }
        y + tall
    }

    /// The agent's reasoning: a line that opens to show it.
    fn draw_thinking(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (key, text, writing): ((usize, usize), &str, bool),
        (x, mut y, width): (f32, f32, f32),
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        let open = self.open.contains(&key);
        let row = Rect::new(x - 6.0, y - 2.0, 150.0, 26.0);
        let hovered = ui.hovered(row) && p.clip().contains(ui.mouse);
        let hover = ui.anim(id(("thinking", key)), f32::from(u8::from(hovered)));
        // Its turn is running meanwhile, which draws the next frame.
        let color = if writing {
            mix(t.text_faint, t.text, ui.motion().map_or(0.4, |time| (time * 2.6).sin() * 0.35 + 0.4))
        } else {
            mix(t.text_faint, t.text_muted, hover)
        };
        // The icon, the word and the chevron share the middle of the row, whatever the word's line is tall.
        let mid = y + 11.0;
        icon::draw(p, icon::BRAIN, (x + 7.0, mid), 14.0, color);
        let label = p.layout(if writing { "Thinking" } else { "Thought" }, theme::SMALL, None);
        let label_w = label.width();
        p.text(&label, x + 22.0, mid - label.height() * 0.5, color);
        if !text.trim().is_empty() {
            let glyph = if open { icon::CHEVRON_DOWN } else { icon::CHEVRON_RIGHT };
            icon::draw(p, glyph, (x + 22.0 + label_w + 11.0, mid), 13.0, fade(color, 0.8));
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(row) {
                    self.toggle(key, y);
                }
            }
        }
        let top = y;
        y += 28.0;
        if open {
            let height = self.markdown(p, key, text, width - 22.0, INK_MUTED).height;
            p.rect(Rect::new(x + 6.0, y, 2.0, height), t.border_strong, 1.0);
            self.mark_found(p, key, (x + 22.0, y));
            self.draw_doc(p, ui, key, ((x + 22.0, y), t.text_muted), actions);
            y += height + 12.0;
        }
        self.drew(key, false, Some(top), y);
        y
    }

    /// A tool call: what it was, on what, and how it went; opens to its
    /// input and output. One that changes a file says how many lines it
    /// added and removed, and opens to those lines instead: what went, in
    /// the diff's red, and what came, in its green.
    pub(super) fn draw_tool(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (key, call, live): ((usize, usize), &ToolUse, bool),
        (x, mut y, width): (f32, f32, f32),
        around: Around,
    ) -> f32 {
        let t = p.theme;
        let open = self.open.contains(&key);
        let row = Rect::new(x - 8.0, y - 3.0, width + 16.0, 28.0);
        // A closed row out of sight is its height and nothing more.
        let view = p.clip();
        if !open && (row.bottom() < view.y || row.y > view.bottom() || view.w <= 0.0) {
            return y + 28.0;
        }
        let hovered = ui.hovered(row) && view.contains(ui.mouse);
        let hover = ui.anim(id(("tool", key)), f32::from(u8::from(hovered || open)));
        p.rect(row, fade(t.hover, hover * 0.8), theme::RADIUS_SM);
        let mid = y + 11.0;
        let (glyph, changed, mut about) = {
            let known = self.row(key, call);
            let of = Some(&known.session).filter(|session| !session.is_empty());
            let about = match of.map(|session| (around.worker)(session)) {
                // What the lead did in one of its sessions: which, and what.
                Some(worker) => {
                    let title = worker.map_or_else(|| "A session that is gone".to_owned(), |worker| worker.title);
                    let said = if known.about.is_empty() { title } else { format!("{title} · {}", known.about) };
                    p.layout(&said, theme::SMALL, None)
                }
                None => p.layout(&known.about, Style::mono(12.5), None),
            };
            (known.icon, known.changed, about)
        };
        icon::draw(p, glyph, (x + 7.0, mid), 14.0, mix(t.text_faint, t.text_muted, hover));
        // The row's words are of two fonts and three sizes: all stand on the line of the tool's name.
        let name = p.layout(lead::label(&call.name).unwrap_or(&call.name), theme::LABEL, None);
        let name_w = name.width();
        p.text(&name, x + 22.0, y + 2.0, mix(t.text_muted, t.text, hover));
        // What it added and removed, before the mark of how it went: one that failed changed nothing.
        let counted = changed.filter(|_| !call.is_error).map_or(0.0, |lines| {
            let right = x + width - 24.0;
            right - super::panel::counts(p, lines, right, (&name, y + 2.0)) + 8.0
        });
        // One the user said no to never ran: it says so, where a failure would show its warning.
        let refused = call.denied.then(|| p.layout("Not run", theme::TINY, None));
        let refused_w = refused.as_ref().map_or(0.0, |note| note.width() + 10.0);
        about.truncate(p.fonts, (width - name_w - 76.0 - counted - refused_w).max(0.0));
        p.text(&about, x + 22.0 + name_w + 10.0, about.top_beside(&name, y + 2.0), t.text_faint);
        // How it went, at the row's right.
        let state = (x + width - 8.0, mid);
        if let Some(note) = &refused {
            p.text(note, state.0 - 12.0 - note.width(), note.top_beside(&name, y + 2.0), t.text_faint);
        }
        match (&call.output, call.is_error) {
            _ if call.denied => icon::draw(p, icon::X, state, 13.0, t.text_faint),
            (None, _) if live => spinner(p, ui, state, around.color),
            (None, _) => icon::draw(p, icon::X, state, 13.0, t.text_faint),
            (Some(_), true) => icon::draw(p, icon::ALERT, state, 14.0, t.danger),
            (Some(_), false) => icon::draw(p, icon::CHECK, state, 14.0, fade(t.text_faint, 0.9)),
        }
        if hovered {
            ui.cursor = CursorIcon::Pointer;
            if ui.clicked(row) {
                self.toggle(key, y);
            }
        }
        let top = y;
        y += 28.0;
        if open && changed.is_some() {
            let lines = (key.0, diff_key(key.1));
            let height = self.diff(p, lines, call, width - 46.0).height;
            let frame = Rect::new(x + 22.0, y + 2.0, width - 22.0, height + 20.0);
            p.bordered(frame, t.code_bg, theme::RADIUS_SM, 1.0, t.border);
            self.mark_found(p, lines, (frame.x + 12.0, frame.y + 10.0));
            let doc = self.diff(p, lines, call, width - 46.0);
            doc.draw(p, ui, (frame.x + 12.0, frame.y + 10.0), t.text_muted, false, None);
            y = frame.bottom() + if call.is_error { 6.0 } else { 10.0 };
        }
        // The lines say what an edit did: of its answer, only why it failed is worth reading.
        if open && (changed.is_none() || call.is_error) {
            // An edit that said nothing has nothing to show here.
            let nothing = changed.is_some() && call.output.as_deref().is_none_or(str::is_empty);
            if !nothing {
                let said = (key.0, detail_key(key.1));
                let height = self.detail(p, said, call, changed.is_some(), width - 46.0).height;
                let frame = Rect::new(x + 22.0, y + 2.0, width - 22.0, height + 20.0);
                p.bordered(frame, t.code_bg, theme::RADIUS_SM, 1.0, t.border);
                let ink = if call.is_error { mix(t.text_muted, t.danger, 0.5) } else { t.text_muted };
                self.mark_found(p, said, (frame.x + 12.0, frame.y + 10.0));
                let doc = self.detail(p, said, call, changed.is_some(), width - 46.0);
                doc.draw(p, ui, (frame.x + 12.0, frame.y + 10.0), ink, false, None);
                y = frame.bottom() + 10.0;
            }
        }
        self.drew(key, false, Some(top), y);
        y
    }
}

/// The ground of a card that stands in the conversation: a step off the canvas, and no outline.
pub(super) fn card_ground(t: &theme::Palette) -> Color {
    if t.is_light() { mix(t.bg, t.panel, 0.7) } else { t.surface }
}

/// Shows as much of a step, drawn since `since` from `top` to `bottom`, as `fold` says, and the rail that ties
/// the steps of an opened run together at the left of its column (`x`, `width`). Returns where it ends.
fn unfold(p: &mut Painter, since: usize, fold: Fold, (x, width): (f32, f32), (top, bottom): (f32, f32)) -> f32 {
    let end = top + (bottom - top) * fold.shows;
    if fold.shows < 1.0 {
        p.clip_since(since, Rect::new(x - 12.0, top - 3.0, width + 24.0, end - top + 3.0));
        // It is gone a little before its room is: what is squeezed is never read.
        p.fade_since(since, fold.shows * fold.shows);
    }
    if fold.rail > 0.0 {
        p.rect(Rect::new(x + 7.0, top - 2.0, 1.0, end - top), fade(p.theme.border_strong, fold.rail), 0.0);
    }
    end
}

/// The icon that says what kind of tool `name` is, whichever engine named it.
pub(super) fn tool_icon(name: &str) -> char {
    let name = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
    if has(&["todo", "plan", "taskcreate", "taskupdate", "tasklist", "taskget"]) {
        icon::LIST
    } else if name == "skill" {
        icon::SPARKLES
    } else if has(&["bash", "shell", "powershell", "command"]) {
        icon::TERMINAL
    } else if has(&["web", "fetch", "browser"]) {
        icon::GLOBE
    } else if has(&["write", "edit", "notebook"]) {
        icon::PEN
    } else if has(&["grep", "search", "glob", "find", "list"]) {
        icon::SEARCH
    } else if has(&["read", "file"]) {
        icon::FILE
    } else if has(&["task", "agent", "sendmessage"]) {
        icon::BOT
    } else {
        icon::WRENCH
    }
}

/// Whether `link` is an address of a scheme the app does not open
/// (`vscode://`, `sms:`): not a path, a drive (`C:\x`) or a line in a
/// file (`main.rs:12`).
fn other_scheme(link: &str) -> bool {
    let Some((scheme, rest)) = link.split_once(':') else { return false };
    scheme.len() > 1
        && scheme != "file"
        && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        && scheme.as_bytes()[0].is_ascii_alphabetic()
        && !rest.starts_with(|c: char| c.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_taken_back_takes_only_itself_along() {
        let mut session = Session::new("a");
        session.prompt("Hi", "");
        session.apply(&AgentEvent::Thinking("Hm.".into()));
        session.apply(&AgentEvent::Text("Hello.".into()));
        let mut thread = Thread::new(session);
        let hear = |thread: &mut Thread, event: AgentEvent| {
            thread.session.apply(&event);
            thread.heard(&event);
        };
        // The user opened the reasoning of the first reply and marked some of its words.
        thread.open_block(1, 0);
        let at = |entry: usize| (entry, (entry, 1), DocPos::default());
        thread.selection = Some(Marked { from: at(1), to: at(1) });
        thread.open_find("hello", true, false);
        // The next reply begins, shows its reasoning, which the user opens, and breaks off.
        hear(&mut thread, AgentEvent::ReplyStarted);
        hear(&mut thread, AgentEvent::Thinking("Again.".into()));
        assert!(!thread.saying(), "it thought, and said nothing yet");
        thread.open_block(2, 0);
        thread.seen.resize_with(3, Seen::default);
        hear(&mut thread, AgentEvent::TakenBack);
        thread.took_back();
        assert_eq!(thread.session.entries.len(), 2);
        assert!(thread.open.contains(&(1, 0)) && !thread.open.contains(&(2, 0)), "{:?}", thread.open);
        assert!(thread.selection.is_some() && thread.find.is_some() && thread.seen.len() == 2);
        // What was marked in the reply that went goes with it.
        hear(&mut thread, AgentEvent::ReplyStarted);
        thread.selection = Some(Marked { from: at(1), to: at(2) });
        hear(&mut thread, AgentEvent::TakenBack);
        thread.took_back();
        assert!(thread.selection.is_none());
    }

    #[test]
    fn a_note_stays_in_its_column_however_long_it_is() {
        let fonts = crate::text::Fonts::load();
        let (mut atlas, mut images) = (crate::text::GlyphAtlas::default(), crate::image::ImageAtlas::default());
        let view = Rect::new(0.0, 0.0, 1440.0, 900.0);
        let palette = theme::Scheme::Black.palette();
        // A command sent to the background names itself by all it runs.
        let command = "A background task finished: gh run watch 49304225991 --interval 30 --exit-status \
                       > /tmp/parser/ci_watch.txt 2>&1; echo \"exit=$?\" >> /tmp/parser/ci_watch.txt";
        let script = "A background task failed: set -e\ncargo build --release\n\tcargo test --workspace";
        let endless = "né".repeat(40_000);
        for width in [0.0, 60.0, 320.0, 760.0, 1200.0] {
            let mut instances = Vec::new();
            let mut p = Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, palette);
            for text in [command, script, endless.as_str()] {
                let (next, words) = divider(&mut p, text, (200.0, 100.0, width));
                assert!((next - 134.0).abs() < f32::EPSILON, "a note is as tall as its row is counted");
                let Some(words) = words else {
                    // Nothing to tell: it is all there, or there is no column to speak of.
                    let whole = !text.contains('\n') && p.layout(text, theme::TINY, None).width() <= width - 80.0;
                    assert!(whole || width < 1.0, "{width}: less than it says, and no tooltip for the rest");
                    continue;
                };
                assert!(words.x >= 200.0 && words.x + words.w <= 200.0 + width.max(0.1), "{width}: {words:?}");
                assert!(words.h < 20.0, "{width}: one line, {words:?}");
            }
            // Every rule and letter of them is inside the column.
            assert!(instances.len() > 6 || width < 1.0, "{width}: rules and letters were drawn");
            let wide = instances.iter().map(|i| i.rect[0] + i.rect[2]).fold(0.0, f32::max);
            assert!(wide <= 200.0 + width.max(0.1) + 0.5, "{width}: drawn to {wide}");
        }
        // One that fits is shown as it is, between its rules, with nothing left to tell.
        let mut instances = Vec::new();
        let mut p = Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, palette);
        let short = "Forked from \u{201c}Billing\u{201d}";
        let (note, cut) = note_line(&p, short, 760.0);
        assert!(!cut && (note.width() - p.layout(short, theme::TINY, None).width()).abs() < f32::EPSILON);
        assert!(divider(&mut p, short, (200.0, 100.0, 760.0)).1.is_none());
    }

    #[test]
    fn a_link_and_a_copy_button_in_a_thought_do_what_they_say() {
        let fonts = crate::text::Fonts::load();
        let (mut atlas, mut images) = (crate::text::GlyphAtlas::default(), crate::image::ImageAtlas::default());
        let view = Rect::new(0.0, 0.0, 800.0, 600.0);
        let mut thread = Thread::new(Session::new("scout"));
        let mut ui = Ui::default();
        // The words of an open thought start 22 to the right and 28 down.
        let mut click = |index: usize, text: &str, mouse: (f32, f32)| {
            let key = (index, 0);
            thread.open.insert(key);
            let (mut instances, mut actions) = (Vec::new(), Vec::new());
            let palette = theme::Scheme::Black.palette();
            let mut p = Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, palette);
            ui.begin(0.016, 1.0);
            (ui.mouse, ui.press_pos, ui.released) = (mouse, mouse, true);
            thread.draw_thinking(&mut p, &mut ui, (key, text, false), (0.0, 0.0, 622.0), &mut actions);
            ui.end();
            actions
        };
        let opened = click(0, "[the docs](https://example.com)", (40.0, 38.0));
        assert!(matches!(&opened[..], [Action::OpenLink(link)] if link == "https://example.com"));
        let copied = click(1, "```\nls\n```", (580.0, 42.0));
        assert!(matches!(&copied[..], [Action::Copy(code)] if code.trim() == "ls"));
    }

    #[test]
    fn a_subagents_brief_never_shares_a_layout_with_what_it_did() {
        // An edit as the first thing it did had the brief's key: each threw the other's layout away.
        for block in 0..10_000 {
            assert!(![block, detail_key(block), diff_key(block)].contains(&BRIEF_KEY), "{block}");
        }
    }

    #[test]
    fn a_note_is_made_one_line_only_when_it_is_not() {
        assert!(matches!(one_line("Summarised · 39.6k → 11.1k tokens", 320), Cow::Borrowed(_)));
        assert_eq!(one_line("set -e\r\ncargo\tbuild", 320), "set -e  cargo build");
        // Cut between characters, never inside one.
        assert_eq!(one_line("née Æsir", 2), "né…");
        assert_eq!(one_line("né", 2), "né");
        assert_eq!(note_told(&"é".repeat(NOTE_TOLD + 5)).chars().count(), NOTE_TOLD + 1);
        assert_eq!(note_told("a\nb"), "a\nb", "a tooltip keeps the lines");
    }

    #[test]
    fn page_keys_move_what_is_shown_and_let_go_of_its_end() {
        let mut thread = Thread::new(Session::new("scout"));
        assert!(thread.follow, "a conversation follows its newest message");
        thread.page(false, false);
        assert!(!thread.follow, "going up lets go of it, as the wheel does");
        // Nothing to scroll: down is the end already, and it follows again.
        thread.page(true, false);
        assert!(thread.follow);
        thread.page(false, true);
        assert!(!thread.follow);
        thread.page(true, true);
        assert!(thread.follow, "the end follows the newest message");
        // A subagent open in its place is what the keys move.
        thread.sub = Some("call-1".into());
        thread.page(false, false);
        assert!(thread.follow && !thread.sub_follow);
    }

    #[test]
    fn schemes_are_told_from_paths() {
        for scheme in ["vscode://file/a", "slack:open", "obsidian://open"] {
            assert!(other_scheme(scheme), "{scheme}");
        }
        for path in ["main.rs:12", r"C:\x.html", "C:/x.html", "file:///x", "page.html", "a/b:c", "tel:123"] {
            assert!(!other_scheme(path), "{path}");
        }
    }

    #[test]
    fn tools_get_icons_by_what_they_do() {
        assert_eq!(tool_icon("Bash"), icon::TERMINAL);
        assert_eq!(tool_icon("WebSearch"), icon::GLOBE);
        assert_eq!(tool_icon("search"), icon::SEARCH);
        assert_eq!(tool_icon("Read"), icon::FILE);
        assert_eq!(tool_icon("MultiEdit"), icon::PEN);
        assert_eq!(tool_icon("Task"), icon::BOT);
        assert_eq!((tool_icon("TaskUpdate"), tool_icon("TodoWrite")), (icon::LIST, icon::LIST));
        assert_eq!(tool_icon("mcp__thing__do"), icon::WRENCH);
    }

    #[test]
    fn the_turns_subagents_are_listed_with_how_each_is_doing() {
        let agent = |id: &str, about: &str, output: Option<&str>, activity: &str| {
            Block::Tool(ToolUse {
                id: id.into(),
                name: "Agent".into(),
                input: serde_json::json!({ "subagent_type": "Explore", "description": about }).to_string(),
                output: output.map(str::to_owned),
                activity: activity.into(),
                ..ToolUse::default()
            })
        };
        let reply = |blocks: Vec<Block>| Entry::from(Reply { blocks, ..Reply::default() });
        let mut thread = Thread::new(Session::new("a"));
        thread.session.prompt("first", "");
        let earlier = agent("old", "", Some("found"), "Done · 1 tool call · 2.0k tokens · 3s");
        thread.session.entries.push(reply(vec![earlier]));
        thread.session.prompt("second", "");
        thread.session.entries.push(reply(vec![
            agent("a1", "Find the escapes", None, "Reading src/tokenizer.rs · 2 tool calls"),
            agent("a2", "List the tests", Some("14 tests"), "Done · 3 tool calls · 28.8k tokens · 12s"),
        ]));
        // Sent to the background: its call returned at once, and it works on.
        let background = agent("a3", "Run the tests", Some("Started."), "cargo test · 1 tool call");
        // A command sent to the background, with the task news older sessions saved for it: no subagent.
        let command = Block::Tool(ToolUse {
            id: "b1".into(),
            name: "Bash".into(),
            output: Some("Command running in background".into()),
            activity: "Done · 0 tool calls · 0 tokens · 0s".into(),
            ..ToolUse::default()
        });
        thread.session.entries.push(reply(vec![background, command]));
        thread.busy = true;
        let listed = |thread: &Thread| -> Vec<(String, bool, bool)> {
            let listed = thread.subagents(9);
            assert_eq!(
                (listed.count, listed.working),
                (listed.rows.len(), listed.rows.iter().filter(|a| a.running).count())
            );
            listed.rows.into_iter().map(|agent| (agent.label.to_string(), agent.running, agent.open)).collect()
        };
        let row = |label: &str, running, open| (label.to_owned(), running, open);
        assert_eq!(
            listed(&thread),
            [
                row("Find the escapes", true, false),
                row("Run the tests", true, false),
                row("List the tests", false, false),
                row("Explore", false, false)
            ],
            "those at work, then those that ended, the newest first; with no description, its kind"
        );
        // Opening one changes which is marked and nothing else, whichever turn it is of.
        for (at, id) in [(2, "a2"), (3, "old")] {
            thread.open_agent(Some(id.into()));
            let open: Vec<bool> = listed(&thread).iter().map(|row| row.2).collect();
            assert_eq!(open, [0, 1, 2, 3].map(|row| row == at), "{id}");
        }
        thread.open_agent(None);
        // Fewer than there are: those at work come first, and all are counted.
        let few = thread.subagents(3);
        assert_eq!((few.rows.len(), few.count, few.working), (3, 4, 2));
        assert_eq!((few.rows[2].label.as_ref(), thread.subagents(1).rows.len()), ("List the tests", 1));
        // Nothing works once the turn is over, and nothing is gone once the user writes again.
        thread.busy = false;
        let ended =
            ["Run the tests", "List the tests", "Find the escapes", "Explore"].map(|label| row(label, false, false));
        assert_eq!(listed(&thread), ended);
        thread.session.prompt("third", "");
        thread.busy = true;
        assert_eq!(listed(&thread), ended);
        assert_eq!(Thread::new(Session::new("a")).subagents(9).count, 0);
    }

    #[test]
    fn a_subagent_of_an_earlier_turn_still_at_work_is_listed_and_kept() {
        let reply = |blocks: Vec<Block>| Entry::from(Reply { blocks, ..Reply::default() });
        let call = |id: &str, name: &str, input: Value, output: &str, activity: &str| {
            Block::Tool(ToolUse {
                id: id.into(),
                name: name.into(),
                input: input.to_string(),
                output: Some(output.into()),
                activity: activity.into(),
                ..ToolUse::default()
            })
        };
        let mut thread = Thread::new(Session::new("a"));
        let old = ("Old helper".to_owned(), false);
        // A session saved by an earlier process: a helper it lost says it was working, and is not.
        thread.session.prompt("before", "");
        let stale = serde_json::json!({ "description": "Old helper", "run_in_background": true });
        thread.session.entries.push(reply(vec![call(
            "old",
            "Agent",
            stale,
            "Async agent launched",
            "Editing · 3 tool calls",
        )]));
        thread.session.prompt("build billing", "");
        let helper = serde_json::json!({ "description": "Billing helper", "run_in_background": true });
        thread.session.entries.push(reply(vec![call(
            "helper",
            "Agent",
            helper,
            "Async agent launched",
            "Editing CustomerForm.tsx · 40 tool calls",
        )]));
        thread.live = true;
        thread.subagents_at_work(vec!["helper".into()]);
        let listed = |thread: &Thread| -> Vec<(String, bool)> {
            thread.subagents(9).rows.into_iter().map(|agent| (agent.label.to_string(), agent.running)).collect()
        };
        assert_eq!(listed(&thread), [("Billing helper".to_owned(), true), old.clone()]);
        assert!(thread.at_work());
        // The user writes again and the agent only sends the helper a message: it is still listed, and at work.
        thread.session.prompt("tweak the bar", "");
        let message =
            serde_json::json!({ "to": "a43531521f07132f1", "summary": "Add shell bar tweak to billing build" });
        thread.session.entries.push(reply(vec![call("send", "SendMessage", message, "{\"success\":true}", "")]));
        assert_eq!(listed(&thread), [("Billing helper".to_owned(), true), old.clone()], "listed across turns");
        assert!(thread.at_work(), "its process is not closed by itself");
        // Opened from the list, it is the one shown; and the list is as it was.
        thread.open_agent(Some("helper".into()));
        let open: Vec<bool> = thread.subagents(9).rows.iter().map(|agent| agent.open).collect();
        assert_eq!(open, [true, false]);
        thread.open_agent(None);
        // One known only by a message to it says what that is about, and has nothing to open.
        let message = serde_json::json!({ "to": "a9", "summary": "Go on with the proof" });
        thread.session.entries.push(reply(vec![call("again", "SendMessage", message, "{\"success\":true}", "")]));
        thread.subagents_at_work(vec!["helper".into(), "again".into()]);
        let rows = thread.subagents(9).rows;
        assert_eq!((rows[0].label.as_ref(), rows[0].running, rows[0].opens), ("Go on with the proof", true, false));
        assert!(rows[1..].iter().all(|agent| agent.opens));
        thread.session.entries.pop();
        thread.subagents_at_work(vec!["helper".into()]);
        // Its card in the earlier turn knows it works; the stale one does not, though its process is up.
        let card = |thread: &Thread, at: usize| match &thread.session.entries[at] {
            Entry::Reply(reply) => match &reply.blocks[0] {
                Block::Tool(call) => thread.running(call, false),
                _ => unreachable!(),
            },
            _ => unreachable!(),
        };
        assert!(card(&thread, 3));
        assert!(!card(&thread, 1), "what a lost process left says nothing of this one");
        // It ends: nothing is at work any more, and it is listed still.
        thread.subagents_at_work(Vec::new());
        let ended = [("Billing helper".to_owned(), false), old];
        assert_eq!(listed(&thread), ended);
        assert!(!thread.at_work());
        // Its process goes while it works: the conversation says so, and its card how it ended.
        thread.subagents_at_work(vec!["helper".into()]);
        assert!(thread.background_lost());
        assert!(thread.working.is_none() && !thread.at_work());
        let Some(Entry::Note { text }) = thread.session.entries.last() else { panic!("no note") };
        assert_eq!(text, "A subagent was stopped with the agent's process: Billing helper");
        let Some(stopped) = thread.session.find_tool("helper") else { panic!("no call") };
        assert!(!at_work(stopped));
        // A process that never said goes by what calls say: of an earlier turn's none is at work.
        thread.live = true;
        assert_eq!(listed(&thread), ended);
    }

    #[test]
    fn what_is_marked_runs_from_block_to_block() {
        // Dragged from the middle of the third block drawn up into the first.
        let marked = Marked { from: (2, (5, 0), (1, 4)), to: (0, (3, 0), (0, 7)) };
        let end = (3, 9);
        assert_eq!(marked.within(0, end), Some(((0, 7), end)), "from where the drag is to the block's end");
        assert_eq!(marked.within(1, end), Some(((0, 0), end)), "all of a block between");
        assert_eq!(marked.within(2, end), Some(((0, 0), (1, 4))), "up to where the drag began");
        assert_eq!(marked.within(3, end), None);
        // Within one block, either way round; nothing marked is nothing.
        let one = Marked { from: (1, (4, 0), (0, 9)), to: (1, (4, 0), (0, 2)) };
        assert_eq!(one.within(1, end), Some(((0, 2), (0, 9))));
        assert_eq!(Marked { to: one.from, ..one }.within(1, end), None);
    }

    #[test]
    fn a_turns_problem_lands_on_its_reply() {
        let mut thread = Thread::new(Session::new("a"));
        thread.session.prompt("hi", "");
        thread.begin_turn();
        thread.session.apply(&atroxabot_core::AgentEvent::Text("Half an ans".into()));
        thread.end_turn(Some("The connection dropped.".into()));
        assert!(!thread.busy && thread.started.is_none());
        // A turn the user stopped is not a failure, whatever the engine says.
        let mut stopped = Thread::new(Session::new("a"));
        stopped.session.prompt("hi", "");
        stopped.begin_turn();
        stopped.session.apply(&atroxabot_core::AgentEvent::Text("Half".into()));
        stopped.stopping = true;
        stopped.end_turn(Some("The turn ended with an error.".into()));
        assert!(matches!(stopped.session.entries.last(), Some(Entry::Reply(r)) if r.problem.is_empty()));
        assert!(
            matches!(thread.session.entries.last(), Some(Entry::Reply(r)) if r.problem == "The connection dropped.")
        );
    }
}
