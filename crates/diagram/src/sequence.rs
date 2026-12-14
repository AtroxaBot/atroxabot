//! Sequence diagrams (`sequenceDiagram`): participants in a row, each with a lifeline down from
//! it, and the messages they send each other from the top down, in blocks that say when they
//! happen.
//!
//! What is read: `participant` and `actor`, each with an `as` alias, and those only a message
//! names, in the order they first appear; `box` around participants, with a colour and a title;
//! `create` and `destroy`; a participant's attributes (`@{ "type": "actor", "alias": "Words" }`);
//! messages drawn solid or dashed (`->>`, `-->>`, `->`, `-->`, `-x`, `--x`, `-)`, `--)`,
//! `<<->>`, `<<-->>`, and the half arrowheads `-|\`, `-|/`, `-\\`, `-//` and their mirrors, drawn
//! whole), to another or to itself or to the middle of a lifeline (`()`), with their words after a
//! `:`; `activate`, `deactivate` and the `+` and `-` after an arrow, nested side by side; notes
//! left of, right of and over one participant or two; the blocks `loop`, `alt` with `else`,
//! `opt`, `par` with `and`, `critical` with `option`, `break` and `rect` (a band of a colour),
//! nested; `autonumber` (counting in hundredths: `autonumber 1.5 0.25`), and a `title` line.
//! `link`, `links`, `properties` and `details` are passed over: a diagram here opens nothing.

use std::collections::HashMap;

use crate::look;
use crate::scene::{Align, Dash, Font, Head, Measure, Paint, Point, Rect, Role, Scene, Stroke};
use crate::text;
use crate::{Chart, Source};

/// The most participants drawn.
const MOST: usize = 100;
/// The most messages, notes and other steps read.
const STEPS: usize = 2000;
/// How deep blocks are nested before the deeper ones are drawn flat.
const DEEPEST: usize = 24;

/// The least room between two participants' boxes.
const SPACE: f32 = 32.0;
/// The least room between two lifelines, so that a message between them is no stub.
const APART: f32 = 120.0;
/// Room between the participants' boxes and the first step under them, and the last step and
/// where the lifelines end.
const HEAD_GAP: f32 = 24.0;
/// Room between one step and the next.
const GAP: f32 = 20.0;
/// How far a message's words stand above its line.
const RISE: f32 = 6.0;
/// Room on each side of a message's words, from the lifelines it joins.
const ROOM: f32 = 24.0;
/// The width a message's words are wrapped at.
const WRAP: f32 = 280.0;
/// How far a message to itself reaches out from its lifeline, and how far down it comes back.
const BOW: (f32, f32) = (36.0, 20.0);
/// How round the corners of a message to itself are.
const BEND: f32 = 6.0;
/// How wide an activation's bar is, and how far a bar inside another is set aside.
const BAR: (f32, f32) = (10.0, 5.0);
/// How far a bar reaches past the messages it starts and ends at, so that an arrow lands on it.
const REACH: f32 = 8.0;
/// Room between a note's words and its outline: across, and up and down.
const NOTE_PAD: (f32, f32) = (12.0, 8.0);
/// The width a note's words are wrapped at.
const NOTE_WRAP: f32 = 200.0;
/// The narrowest note.
const NOTE_LEAST: f32 = 64.0;
/// How far a note over two participants reaches past each of their lifelines.
const NOTE_REACH: f32 = 20.0;
/// How far a note beside a lifeline stands from it.
const NOTE_OFF: f32 = 12.0;
/// Room between a block's frame and what is in it.
const FRAME_PAD: f32 = 16.0;
/// How round a block's corners are.
const FRAME_RADIUS: f32 = 8.0;
/// Room around the word in a block's tab: across, and up and down.
const TAB_PAD: (f32, f32) = (8.0, 4.0);
/// How much of a tab's lower right corner is cut off.
const CUT: f32 = 6.0;
/// Room between a `box` and the participants in it.
const GROUP_PAD: f32 = 12.0;
/// How large an actor's figure is.
const FIGURE: (f32, f32) = (24.0, 36.0);
/// How large the circle of a message's number is.
const BADGE: f32 = 18.0;
/// Room between a message's number and its words.
const BADGE_GAP: f32 = 6.0;
/// How far the words of a message to itself start from its lifeline.
const LEAD: f32 = 8.0;
/// Half the size of the cross where a lifeline ends.
const ARM: f32 = 7.0;
/// How tall a diagram grows before its participants are shown again at its foot.
const TALL: f32 = 500.0;

/// How a participant is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Figure {
    /// A box with its name in it.
    Box,
    /// A small person over its name.
    Actor,
}

/// Someone who sends and receives messages.
#[derive(Debug, Clone, PartialEq)]
struct Member {
    id: String,
    text: String,
    figure: Figure,
    /// The `box` it stands in.
    group: Option<usize>,
    /// Whether a message makes it on the way down (`create`), rather than it being there at the top.
    created: bool,
}

/// A `box` around participants.
#[derive(Debug, Clone, PartialEq)]
struct Group {
    title: String,
    /// The colour the text gives its outline.
    paint: Option<Paint>,
}

/// A message from one participant to another, or to itself.
#[derive(Debug, Clone, PartialEq)]
struct Message {
    from: usize,
    to: usize,
    text: String,
    dashed: bool,
    heads: (Head, Head),
    /// Whether the sender and the receiver become active with it.
    wake: (bool, bool),
    /// Whether the sender's activation ends with it (`-`).
    rest: bool,
    /// Its number, in hundredths (`autonumber 1.5 0.25`).
    number: Option<u32>,
    /// Whether it makes its receiver (`create`).
    creates: bool,
    /// The participant whose lifeline ends with it (`destroy`).
    ends: Option<usize>,
}

/// Where a note stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Left(usize),
    Right(usize),
    /// Over one participant, or across two.
    Over(usize, usize),
}

/// A kind of block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    Loop,
    Alt,
    Opt,
    Par,
    Critical,
    Break,
    /// A band of a colour, with no word of its own.
    Rect(Paint),
}

impl Block {
    /// The word in its tab.
    fn word(self) -> &'static str {
        match self {
            Self::Loop => "loop",
            Self::Alt => "alt",
            Self::Opt => "opt",
            Self::Par => "par",
            Self::Critical => "critical",
            Self::Break => "break",
            Self::Rect(_) => "",
        }
    }
}

/// What parts a block into its cases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Divider {
    Else,
    And,
    Option,
}

impl Divider {
    /// The word it is labelled with.
    fn word(self) -> &'static str {
        match self {
            Self::Else => "else",
            Self::And => "and",
            Self::Option => "option",
        }
    }
}

/// One step down the diagram.
#[derive(Debug, Clone, PartialEq)]
enum Event {
    Message(Message),
    Note { place: Place, text: String },
    Activate(usize),
    Deactivate(usize),
    Open { block: Block, text: String },
    Divide { divider: Divider, text: String },
    Close,
}

/// A sequence diagram, read.
#[derive(Debug, Default)]
struct Sequence {
    title: String,
    members: Vec<Member>,
    groups: Vec<Group>,
    events: Vec<Event>,
}

/// Reads a sequence diagram. A `title` line gives `title`.
pub(crate) fn parse(source: &mut Source, title: &mut String) -> Box<dyn Chart> {
    let mut reader = Reader::default();
    let lines = std::mem::take(&mut source.lines);
    for line in &lines {
        for statement in statements(line.text) {
            if let Err(problem) = reader.statement(statement) {
                source.problem(line.number, problem);
            }
        }
    }
    let last = lines.last().map_or(1, |line| line.number);
    for problem in reader.finish() {
        source.problem(last, problem);
    }
    if !reader.chart.title.is_empty() {
        title.clone_from(&reader.chart.title);
    }
    Box::new(reader.chart)
}

/// A line's statements: a `;` ends one, as it does in Mermaid, except the one that closes a
/// character's code (`#9829;`, `#59;` for a `;` in words).
fn statements(line: &str) -> Vec<&str> {
    let (mut parts, mut start) = (Vec::new(), 0);
    for (at, _) in line.match_indices(';') {
        let before = &line[start..at];
        let code = before.rfind('#').map(|hash| &before[hash + 1..]);
        if code.is_some_and(|code| (1..=8).contains(&code.len()) && code.chars().all(|c| c.is_ascii_alphanumeric())) {
            continue;
        }
        parts.push(line[start..at].trim());
        start = at + 1;
    }
    parts.push(line[start..].trim());
    parts.retain(|part| !part.is_empty());
    parts
}

/// The arrows a message is drawn with: what is written, whether it is dashed, and its heads.
/// Of two that start alike the longer comes first. A half arrowhead (`-|\`, `-//`) is drawn
/// whole: the half of it a line points with says nothing more here.
const ARROWS: [(&str, bool, Head, Head); 24] = [
    ("<<-->>", true, Head::Arrow, Head::Arrow),
    ("<<->>", false, Head::Arrow, Head::Arrow),
    ("-->>", true, Head::None, Head::Arrow),
    ("->>", false, Head::None, Head::Arrow),
    ("--x", true, Head::None, Head::Cross),
    ("--)", true, Head::None, Head::Open),
    ("--|\\", true, Head::None, Head::Arrow),
    ("--|/", true, Head::None, Head::Arrow),
    ("--\\\\", true, Head::None, Head::Open),
    ("--//", true, Head::None, Head::Open),
    ("-->", true, Head::None, Head::None),
    ("-x", false, Head::None, Head::Cross),
    ("-)", false, Head::None, Head::Open),
    ("-|\\", false, Head::None, Head::Arrow),
    ("-|/", false, Head::None, Head::Arrow),
    ("-\\\\", false, Head::None, Head::Open),
    ("-//", false, Head::None, Head::Open),
    ("->", false, Head::None, Head::None),
    ("/|--", true, Head::Arrow, Head::None),
    ("/|-", false, Head::Arrow, Head::None),
    ("//--", true, Head::Open, Head::None),
    ("//-", false, Head::Open, Head::None),
    ("\\\\--", true, Head::Open, Head::None),
    ("\\\\-", false, Head::Open, Head::None),
];

/// What is known while a sequence diagram is read.
#[derive(Debug, Default)]
struct Reader {
    chart: Sequence,
    /// Each participant's place, by its name.
    named: HashMap<String, usize>,
    /// How many activations each participant has open.
    active: Vec<u32>,
    /// The blocks that are open, the innermost last.
    blocks: Vec<Block>,
    /// How many blocks were opened past what is drawn: their ends close nothing.
    past: usize,
    /// Whether that was said.
    flat: bool,
    /// The `box` that is open.
    group: Option<usize>,
    /// The next message's number and how much each adds, in hundredths, while `autonumber` is on.
    numbers: Option<(u32, u32)>,
    /// Participants that the next message to them makes.
    creating: Vec<usize>,
    /// Participants whose lifeline the next message they take part in ends.
    ending: Vec<usize>,
}

impl Reader {
    /// Reads one statement into the diagram.
    fn statement(&mut self, statement: &str) -> Result<(), String> {
        if let Some(title) = after_word(statement, "title").or_else(|| after_word(statement, "title:")) {
            self.chart.title = text::label(title.trim_start_matches(':'));
            return Ok(());
        }
        let (first, rest) = statement.split_once(char::is_whitespace).unwrap_or((statement, ""));
        let rest = rest.trim();
        match first.to_ascii_lowercase().as_str() {
            "participant" => self.declare(rest, Figure::Box, false),
            "actor" => self.declare(rest, Figure::Actor, false),
            "create" => {
                let (kind, rest) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
                match kind.to_ascii_lowercase().as_str() {
                    "participant" => self.declare(rest.trim(), Figure::Box, true),
                    "actor" => self.declare(rest.trim(), Figure::Actor, true),
                    _ => Err("create needs a participant or an actor".to_owned()),
                }
            }
            "destroy" => {
                let member = self.member(rest)?;
                self.ending.push(member);
                Ok(())
            }
            "box" => {
                let (paint, title) = group_heading(rest);
                self.chart.groups.push(Group { title: text::label(title), paint });
                self.group = Some(self.chart.groups.len() - 1);
                Ok(())
            }
            "end" if rest.is_empty() => self.close(),
            "autonumber" => self.autonumber(rest),
            "activate" => self.activate(rest),
            "deactivate" => {
                let member = self.member(rest)?;
                if self.active[member] == 0 {
                    return Err(format!("{rest} is not active"));
                }
                self.active[member] -= 1;
                self.push(Event::Deactivate(member))
            }
            "note" => self.note(rest),
            "loop" => self.open(Block::Loop, rest),
            "alt" => self.open(Block::Alt, rest),
            "opt" => self.open(Block::Opt, rest),
            "par" | "par_over" => self.open(Block::Par, rest),
            "critical" => self.open(Block::Critical, rest),
            "break" => self.open(Block::Break, rest),
            "rect" => {
                let paint = tint(rest);
                self.open(Block::Rect(paint.unwrap_or(Paint::Role(Role::Group))), "")?;
                if paint.is_none() { Err(format!("{} is no colour", text::clip(rest))) } else { Ok(()) }
            }
            "else" => self.divide(Divider::Else, rest),
            "and" => self.divide(Divider::And, rest),
            "option" => self.divide(Divider::Option, rest),
            // What a browser would open: nothing here does.
            "link" | "links" | "properties" | "details" => Ok(()),
            _ => self.message(statement),
        }
    }

    /// The participant called `id`: the one there is, or a new one at the end of the row.
    fn member(&mut self, id: &str) -> Result<usize, String> {
        let id = id.trim();
        if id.is_empty() {
            return Err("a participant needs a name".to_owned());
        }
        if let Some(&member) = self.named.get(id) {
            return Ok(member);
        }
        if self.chart.members.len() >= MOST {
            return Err(format!("only the first {MOST} participants are drawn"));
        }
        self.chart.members.push(Member {
            id: id.to_owned(),
            text: text::label(id),
            figure: Figure::Box,
            group: None,
            created: false,
        });
        self.active.push(0);
        self.named.insert(id.to_owned(), self.chart.members.len() - 1);
        Ok(self.chart.members.len() - 1)
    }

    /// `participant A`, `actor B as Bob`, `participant C@{ "type": "actor" }`, perhaps made by a
    /// message (`create`).
    fn declare(&mut self, rest: &str, figure: Figure, created: bool) -> Result<(), String> {
        // Attributes after the name: only whether it is an actor is drawn.
        let (named, attributes) = match rest.find("@{") {
            Some(at) => {
                let close = rest[at..].find('}').map_or(rest.len(), |end| at + end + 1);
                (format!("{}{}", &rest[..at], &rest[close..]), &rest[at..close])
            }
            None => (rest.to_owned(), ""),
        };
        // A `"type"` says how it is drawn, whatever word declared it; of the kinds only an
        // actor has a figure of its own here.
        let figure = match quoted(attributes, "type") {
            Some(kind) if kind.trim() == "actor" => Figure::Actor,
            Some(_) => Figure::Box,
            None => figure,
        };
        let (id, alias) = match named.split_once(" as ") {
            Some((id, alias)) => (id.trim(), Some(alias)),
            None => (named.trim(), None),
        };
        let known = self.named.contains_key(id);
        let member = self.member(id)?;
        let shown = &mut self.chart.members[member];
        // `as` wins over the attributes' own `"alias"`.
        if let Some(alias) = alias.or_else(|| quoted(attributes, "alias")) {
            shown.text = text::label(alias);
        }
        shown.figure = figure;
        if shown.group.is_none() {
            shown.group = self.group;
        }
        if created {
            if known {
                return Err(format!("{id} is there already, so no message makes it"));
            }
            shown.created = true;
            self.creating.push(member);
        }
        Ok(())
    }

    /// `autonumber`, `autonumber 10`, `autonumber 10 5`, `autonumber 1.5 0.25`, `autonumber off`.
    fn autonumber(&mut self, rest: &str) -> Result<(), String> {
        if rest.eq_ignore_ascii_case("off") {
            self.numbers = None;
            return Ok(());
        }
        // In hundredths, which is as fine as Mermaid counts.
        let hundredths = |word: &str| {
            word.parse::<f64>()
                .ok()
                .filter(|value| value.is_finite() && (0.0..=1e7).contains(value))
                .map(|value| (value * 100.0).round() as u32)
                .ok_or_else(|| format!("{} is no number", text::clip(word)))
        };
        let mut numbers = rest.split_whitespace().map(hundredths);
        let start = numbers.next().transpose()?;
        let step = numbers.next().transpose()?;
        self.numbers = Some((start.unwrap_or(100), step.unwrap_or(100)));
        Ok(())
    }

    /// `activate A`: with the message just before it to or from `A`, it starts at that message.
    fn activate(&mut self, rest: &str) -> Result<(), String> {
        let member = self.member(rest)?;
        self.active[member] += 1;
        if let Some(Event::Message(message)) = self.chart.events.last_mut() {
            if message.to == member && !message.wake.1 {
                message.wake.1 = true;
                return Ok(());
            }
            if message.from == member && !message.wake.0 && !message.rest {
                message.wake.0 = true;
                return Ok(());
            }
        }
        self.push(Event::Activate(member))
    }

    /// `Note right of A: words`, `Note left of A`, `Note over A`, `Note over A,B`.
    fn note(&mut self, rest: &str) -> Result<(), String> {
        let (place, words) = rest.split_once(':').unwrap_or((rest, ""));
        let side = |word: &str| after_word(place, word).and_then(|rest| after_word(rest, "of"));
        let place = if let Some(id) = side("right") {
            Place::Right(self.member(id)?)
        } else if let Some(id) = side("left") {
            Place::Left(self.member(id)?)
        } else if let Some(ids) = after_word(place, "over") {
            let (one, other) = ids.split_once(',').unwrap_or((ids, ids));
            Place::Over(self.member(one)?, self.member(other)?)
        } else {
            return Err(format!("a note stands left of, right of or over someone, not \"{}\"", text::clip(place)));
        };
        self.push(Event::Note { place, text: text::label(words) })
    }

    /// A block's start, if it is not nested too deep to draw.
    fn open(&mut self, block: Block, rest: &str) -> Result<(), String> {
        if self.blocks.len() >= DEEPEST || self.chart.events.len() >= STEPS {
            self.past += 1;
            // Said once: a text that nests too deep does so on many lines.
            if std::mem::replace(&mut self.flat, true) {
                return Ok(());
            }
            return Err(format!("blocks deeper than {DEEPEST}, or past {STEPS} steps, are drawn flat"));
        }
        self.blocks.push(block);
        self.chart.events.push(Event::Open { block, text: text::label(rest) });
        Ok(())
    }

    /// `else`, `and` or `option`: the next case of the block that is open.
    fn divide(&mut self, divider: Divider, rest: &str) -> Result<(), String> {
        if self.past > 0 {
            return Ok(());
        }
        match self.blocks.last() {
            None => Err(format!("{} outside a block", divider.word())),
            Some(Block::Rect(_)) => Err(format!("a rect has no {}", divider.word())),
            Some(_) => self.push(Event::Divide { divider, text: text::label(rest) }),
        }
    }

    /// `end`: of the innermost block, or of the `box`.
    fn close(&mut self) -> Result<(), String> {
        if self.past > 0 {
            self.past -= 1;
        } else if self.blocks.pop().is_some() {
            self.chart.events.push(Event::Close);
        } else if self.group.take().is_none() {
            return Err("an end with nothing to close".to_owned());
        }
        Ok(())
    }

    /// `A->>+B: words`.
    fn message(&mut self, statement: &str) -> Result<(), String> {
        let (said, words) = statement.split_once(':').unwrap_or((statement, ""));
        let found = said.char_indices().filter(|&(_, c)| matches!(c, '-' | '<' | '/' | '\\')).find_map(|(at, _)| {
            ARROWS.iter().find(|(arrow, ..)| said[at..].starts_with(arrow)).map(|arrow| (at, *arrow))
        });
        let Some((at, (arrow, dashed, start, end))) = found else {
            return Err(format!("did not understand \"{}\"", text::clip(statement)));
        };
        // `A()->>()B`: a line to the middle of a lifeline, which is where every line here ends.
        let from = said[..at].trim().trim_end_matches("()").trim_end();
        let mut to = said[at + arrow.len()..].trim();
        let (mut wake, mut rest) = (false, false);
        if let Some(after) = to.strip_prefix('+') {
            (wake, to) = (true, after.trim());
        } else if let Some(after) = to.strip_prefix('-') {
            (rest, to) = (true, after.trim());
        }
        let to = to.strip_prefix("()").unwrap_or(to).trim_start();
        if from.is_empty() || to.is_empty() {
            return Err(format!("a message needs a sender and a receiver: \"{}\"", text::clip(statement)));
        }
        let (from, to) = (self.member(from)?, self.member(to)?);
        let mut problem = None;
        if wake {
            self.active[to] += 1;
        }
        if rest {
            if self.active[from] == 0 {
                problem = Some(format!("{} is not active", self.chart.members[from].id));
                rest = false;
            } else {
                self.active[from] -= 1;
            }
        }
        let creates = self.creating.contains(&to);
        if let Some(at) = self.creating.iter().position(|&member| member == from && member != to) {
            // What sends before a message made it was there all along.
            self.creating.remove(at);
            self.chart.members[from].created = false;
            problem = Some(format!("{} sends before a message makes it", self.chart.members[from].id));
        }
        self.creating.retain(|&member| member != to);
        let ends =
            self.ending.iter().position(|&member| member == to || member == from).map(|at| self.ending.remove(at));
        let number = self.numbers.map(|(next, step)| {
            self.numbers = Some((next.saturating_add(step), step));
            next
        });
        self.push(Event::Message(Message {
            from,
            to,
            text: text::label(words),
            dashed,
            heads: (start, end),
            wake: (false, wake),
            rest,
            number,
            creates,
            ends,
        }))?;
        problem.map_or(Ok(()), Err)
    }

    /// Adds a step, if there is room for it.
    fn push(&mut self, event: Event) -> Result<(), String> {
        if self.chart.events.len() >= STEPS {
            return Err(format!("only the first {STEPS} steps are drawn"));
        }
        self.chart.events.push(event);
        Ok(())
    }

    /// Everything read: what is left open is closed, and what was promised and never came is said.
    fn finish(&mut self) -> Vec<String> {
        let mut problems = Vec::new();
        if !self.blocks.is_empty() || self.past > 0 {
            problems.push("a block is never ended".to_owned());
        }
        if self.group.is_some() {
            problems.push("a box is never ended".to_owned());
        }
        for _ in 0..self.blocks.len() {
            self.chart.events.push(Event::Close);
        }
        for member in std::mem::take(&mut self.creating) {
            self.chart.members[member].created = false;
            problems.push(format!("no message makes {}", self.chart.members[member].id));
        }
        for member in std::mem::take(&mut self.ending) {
            problems.push(format!("no message ends {}", self.chart.members[member].id));
        }
        problems
    }
}

/// The quoted value of `key` in attributes such as `@{ "type": "actor", "alias": "Public API" }`.
fn quoted<'a>(attributes: &'a str, key: &str) -> Option<&'a str> {
    let at = attributes.find(&format!("\"{key}\"")).map(|at| at + key.len() + 2)?;
    let value = attributes[at..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    value.find('"').map(|end| &value[..end])
}

/// What follows `word` at the start of `text`, any case, when a blank or the end comes after it.
fn after_word<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let head = text.get(..word.len())?;
    let rest = &text[word.len()..];
    let parted = rest.is_empty() || rest.starts_with(char::is_whitespace) || word.ends_with(':');
    (head.eq_ignore_ascii_case(word) && parted).then(|| rest.trim())
}

/// A `box` line's colour, if it starts with one, and its title.
fn group_heading(rest: &str) -> (Option<Paint>, &str) {
    let (colour, title) = if rest.get(..3).is_some_and(|start| start.eq_ignore_ascii_case("rgb")) {
        rest.find(')').map_or((rest, ""), |end| (&rest[..=end], &rest[end + 1..]))
    } else {
        rest.split_once(char::is_whitespace).unwrap_or((rest, ""))
    };
    if colour.eq_ignore_ascii_case("transparent") {
        return (None, title.trim());
    }
    match tint(colour) {
        Some(paint) => (Some(paint), title.trim()),
        None => (None, rest),
    }
}

/// The colour `text` names (`rgb(…)`, `rgba(…)`, `#hex`, a name). Its transparency is not
/// needed: a colour only outlines what it is given to, so that what lies inside reads the same
/// in every theme.
fn tint(text: &str) -> Option<Paint> {
    text::color(text).map(|(r, g, b)| Paint::Rgb(r, g, b))
}

/// How wide the circle of a message's number is: round for one or two digits, a pill for more.
fn badge(measure: &dyn Measure, number: u32) -> f32 {
    (room(measure, &written(number), Font::CAPTION, None).0 + 8.0).max(BADGE).round()
}

/// A message's number, from its hundredths: `3`, `1.5`, `1.25`.
fn written(hundredths: u32) -> String {
    let (whole, part) = (hundredths / 100, hundredths % 100);
    match part {
        0 => whole.to_string(),
        _ if part % 10 == 0 => format!("{whole}.{}", part / 10),
        _ => format!("{whole}.{part:02}"),
    }
}

/// How much room `text` takes in `font`: zeros for none.
fn room(measure: &dyn Measure, text: &str, font: Font, wrap: Option<f32>) -> (f32, f32) {
    if text.trim().is_empty() {
        return (0.0, 0.0);
    }
    let (w, h) = measure.text(text, font, wrap);
    let sane = |size: f32| if size.is_finite() { size.clamp(0.0, 4000.0).ceil() } else { 0.0 };
    (sane(w), sane(h))
}

impl Sequence {
    /// How large each participant's head is: a box of the same height for all, or an actor.
    fn heads(&self, measure: &dyn Measure) -> Vec<(f32, f32)> {
        let mut heads: Vec<(f32, f32)> = self
            .members
            .iter()
            .map(|member| match member.figure {
                Figure::Box => look::boxed(measure, &member.text, Font::STRONG),
                Figure::Actor => {
                    let (w, h) = room(measure, &member.text, Font::STRONG, Some(look::WRAP));
                    ((w.max(FIGURE.0) + 8.0).ceil(), FIGURE.1 + 6.0 + h)
                }
            })
            .collect();
        let tallest = self
            .members
            .iter()
            .zip(&heads)
            .filter(|(member, _)| member.figure == Figure::Box)
            .map(|(_, head)| head.1)
            .fold(0.0, f32::max);
        for (member, head) in self.members.iter().zip(&mut heads) {
            if member.figure == Figure::Box {
                head.1 = tallest;
            }
        }
        heads
    }

    /// How much room across each participant takes: its head, or, alone in a `box`, the
    /// box's title.
    fn spans(&self, measure: &dyn Measure, heads: &[(f32, f32)]) -> Vec<(f32, f32)> {
        let mut spans = heads.to_vec();
        for (index, group) in self.groups.iter().enumerate() {
            let inside: Vec<usize> =
                (0..self.members.len()).filter(|&member| self.members[member].group == Some(index)).collect();
            if let [only] = inside[..] {
                spans[only].0 = spans[only].0.max(look::caption(measure, &group.title).0.ceil());
            }
        }
        spans
    }

    /// How much room each step takes: a message's words with its number before them, or a
    /// note's box.
    fn sizes(&self, measure: &dyn Measure) -> Vec<(f32, f32)> {
        self.events
            .iter()
            .map(|event| match event {
                Event::Message(message) => {
                    let (w, h) = room(measure, &message.text, Font::LABEL, Some(WRAP));
                    match message.number {
                        Some(number) => {
                            let badge = badge(measure, number);
                            (if w > 0.0 { badge + BADGE_GAP + w } else { badge }, h.max(BADGE))
                        }
                        None => (w, h),
                    }
                }
                Event::Note { text, .. } => {
                    let (w, h) = room(measure, text, Font::SMALL, Some(NOTE_WRAP));
                    let h = h.max(Font::SMALL.size);
                    ((w + 2.0 * NOTE_PAD.0).max(NOTE_LEAST).ceil(), (h + 2.0 * NOTE_PAD.1).ceil())
                }
                _ => (0.0, 0.0),
            })
            .collect()
    }

    /// Where each participant's lifeline stands: far enough apart for their boxes and for
    /// whatever is said between them.
    fn columns(&self, measure: &dyn Measure, heads: &[(f32, f32)], sizes: &[(f32, f32)]) -> Vec<f32> {
        let count = self.members.len();
        let half = |member: usize| heads[member].0 * 0.5;
        let mut gaps: Vec<f32> = (1..count)
            .map(|right| {
                let (a, b) = (self.members[right - 1].group, self.members[right].group);
                let fences = match (a, b) {
                    _ if a == b => 0.0,
                    (Some(_), Some(_)) => 2.0,
                    _ => 1.0,
                };
                (half(right - 1) + half(right) + SPACE + fences * GROUP_PAD).max(APART)
            })
            .collect();
        // What must fit between two lifelines, as (the left one, the right one, how far apart).
        let mut needs: Vec<(usize, usize, f32)> = Vec::new();
        for (event, &(w, _)) in self.events.iter().zip(sizes) {
            match event {
                Event::Message(message) if message.from == message.to => {
                    needs.push((message.from, message.from + 1, (LEAD + w).max(BOW.0) + ROOM + 2.0 * BAR.1));
                }
                Event::Message(message) => {
                    let (left, right) = (message.from.min(message.to), message.from.max(message.to));
                    let boxed = if message.creates { half(message.to) } else { 0.0 };
                    needs.push((left, right, w + 2.0 * ROOM + boxed));
                }
                Event::Note { place: Place::Right(member), .. } => {
                    needs.push((*member, member + 1, NOTE_OFF + BAR.1 + w + ROOM));
                }
                Event::Note { place: Place::Left(member), .. } if *member > 0 => {
                    needs.push((member - 1, *member, NOTE_OFF + BAR.1 + w + ROOM));
                }
                Event::Note { place: Place::Over(one, other), .. } if one == other => {
                    if *one > 0 {
                        needs.push((one - 1, *one, w * 0.5 + ROOM));
                    }
                    needs.push((*one, one + 1, w * 0.5 + ROOM));
                }
                Event::Note { place: Place::Over(one, other), .. } => {
                    needs.push(((*one).min(*other), (*one).max(*other), w - 2.0 * NOTE_REACH));
                }
                _ => {}
            }
        }
        for (index, group) in self.groups.iter().enumerate() {
            let inside = || (0..count).filter(|&member| self.members[member].group == Some(index));
            if let (Some(first), Some(last)) = (inside().min(), inside().max())
                && first < last
            {
                let title = look::caption(measure, &group.title).0;
                needs.push((first, last, title - half(first) - half(last)));
            }
        }
        // The nearest first: room made for them still holds when more is made for wider ones.
        needs.retain(|&(left, right, _)| left < right && right < count);
        needs.sort_by_key(|&(left, right, _)| right - left);
        for (left, right, need) in needs {
            let have: f32 = gaps[left..right].iter().sum();
            let need = need.min(20_000.0);
            if need > have {
                let more = (need - have) / (right - left) as f32;
                gaps[left..right].iter_mut().for_each(|gap| *gap += more);
            }
        }
        let mut x = half(0);
        let mut columns = vec![x.round()];
        for gap in gaps {
            x += gap;
            columns.push(x.round());
        }
        columns
    }
}

/// Words to draw, perhaps on a plate that hides the lines under them.
#[derive(Debug)]
struct Words {
    at: Point,
    align: (Align, Align),
    text: String,
    /// The plate, in pieces that each match what lies under them.
    plate: Vec<(Rect, Paint)>,
}

/// A block's frame, laid out.
#[derive(Debug)]
struct Frame {
    rect: Rect,
    block: Block,
    text: String,
    /// Where each of its cases after the first starts, with what it is labelled with.
    dividers: Vec<(f32, Divider, String)>,
    /// What its words stand on.
    plates: Vec<(Rect, Paint)>,
}

/// A block while its steps are laid out.
#[derive(Debug)]
struct Opening {
    block: Block,
    text: String,
    top: f32,
    /// How far what is in it reaches, across.
    extent: Option<(f32, f32)>,
    dividers: Vec<(f32, Divider, String)>,
    /// How wide its words need it to be.
    need: f32,
    /// How many blocks were opened before it: the outer of two bands is drawn under the inner.
    order: usize,
}

/// Everything placed, ready to be drawn.
#[derive(Debug, Default)]
struct Plan {
    /// Activations, each with how deep it is nested.
    bars: Vec<(Rect, usize)>,
    arrows: Vec<(Vec<Point>, Stroke, (Head, Head))>,
    /// Notes, each with the width its words are wrapped at.
    notes: Vec<(Rect, String, f32)>,
    frames: Vec<Frame>,
    bands: Vec<(usize, Rect, Paint)>,
    words: Vec<Words>,
    badges: Vec<(Point, u32)>,
    /// Participants made on the way down, and the height of their middle.
    born: Vec<(usize, f32)>,
    /// Participants whose lifeline ends on the way down, and where.
    ended: Vec<(usize, f32)>,
}

/// The walk down a diagram's steps, placing each.
struct Walk<'a> {
    measure: &'a dyn Measure,
    x: &'a [f32],
    heads: &'a [(f32, f32)],
    /// The `box`es, laid out across, and what each is filled with, for what lies on them.
    groups: &'a [(Rect, Paint)],
    /// How tall a block's tab is.
    tab: f32,
    /// How tall one line of a message's words is.
    line: f32,
    /// Where the next step starts.
    y: f32,
    /// Where an activation that a `deactivate` ends now ends.
    mark: f32,
    /// The tops of each participant's open activations, the innermost last.
    bars: Vec<Vec<f32>>,
    open: Vec<Opening>,
    opened: usize,
    plan: Plan,
}

impl Walk<'_> {
    /// Places one step.
    fn event(&mut self, event: &Event, size: (f32, f32)) {
        match event {
            Event::Message(message) if message.from == message.to => self.call(message, size),
            Event::Message(message) => self.message(message, size),
            Event::Note { place, text } => self.note(*place, text, size),
            Event::Activate(member) => {
                let top = self.y - GAP * 0.5;
                self.wake(*member, top);
            }
            Event::Deactivate(member) => self.rest(*member, self.mark),
            Event::Open { block, text } => self.open(*block, text),
            Event::Divide { divider, text } => self.divide(*divider, text),
            Event::Close => self.close(),
        }
    }

    /// Where a message meets `member`'s lifeline, coming from its right or its left: at the
    /// edge of its activations, if it has any.
    fn side(&self, member: usize, right: bool) -> f32 {
        let (x, open) = (self.x[member], self.bars[member].len());
        match (open, right) {
            (0, _) => x,
            (_, false) => x - BAR.0 * 0.5,
            (open, true) => x + (open - 1) as f32 * BAR.1 + BAR.0 * 0.5,
        }
    }

    /// Starts an activation of `member` at `top`.
    fn wake(&mut self, member: usize, top: f32) {
        self.bars[member].push(top.round());
    }

    /// Ends `member`'s innermost activation at `bottom`.
    fn rest(&mut self, member: usize, bottom: f32) {
        if let Some(top) = self.bars[member].pop() {
            let level = self.bars[member].len();
            let x = self.x[member] + level as f32 * BAR.1 - BAR.0 * 0.5;
            let bottom = bottom.round().max(top + 2.0 * REACH);
            self.plan.bars.push((Rect::new(x, top, BAR.0, bottom - top), level));
        }
    }

    /// Makes room for something that reaches from `left` to `right` in the innermost block.
    fn extend(&mut self, left: f32, right: f32) {
        if let Some(open) = self.open.last_mut() {
            let (low, high) = open.extent.unwrap_or((left, right));
            open.extent = Some((low.min(left), high.max(right)));
        }
    }

    /// The innermost band that is open, if any.
    fn band(&self) -> Option<Paint> {
        self.open.iter().rev().find_map(|open| if let Block::Rect(paint) = open.block { Some(paint) } else { None })
    }

    /// What lies under words at `rect`: the innermost band, a `box`, or the canvas.
    fn ground(&self, rect: Rect) -> Paint {
        let boxed = || self.groups.iter().find(|(group, _)| group.holds(rect, 0.5)).map(|(_, paint)| *paint);
        self.band().map(laid).or_else(boxed).unwrap_or(Paint::Role(Role::Canvas))
    }

    /// A plate under words at `plate`, cut where a `box` starts or ends so that each piece is
    /// filled as what is under it.
    fn plate(&self, plate: Rect) -> Vec<(Rect, Paint)> {
        let mut cuts: Vec<f32> = self
            .groups
            .iter()
            .flat_map(|(group, _)| [group.x, group.right()])
            .filter(|&x| x > plate.x && x < plate.right())
            .collect();
        cuts.push(plate.right());
        cuts.sort_by(f32::total_cmp);
        let mut from = plate.x;
        let mut pieces = Vec::new();
        for cut in cuts {
            let piece = Rect::new(from, plate.y, cut - from, plate.h);
            pieces.push((piece, self.ground(piece)));
            from = cut;
        }
        pieces
    }

    /// A message's words in `label`, which ends `RISE` over its line: its number in a circle
    /// first, level with the first line of its words, then the words. Words that reach over a
    /// lifeline between the two it joins (`between`), or over the side of a `box`, stand on a
    /// plate that hides it.
    fn label(&mut self, message: &Message, label: Rect, (low, high): (f32, f32)) {
        // A message to itself has its words beside its bow: lines broken over several start alike.
        let hang = message.from == message.to;
        let plate = label.grown(4.0);
        let under = |x: f32| x > plate.x && x < plate.right();
        let crossed = self.x.iter().any(|&x| x > low + 0.5 && x < high - 0.5 && under(x))
            || self.groups.iter().any(|(group, _)| under(group.x) || under(group.right()));
        let pieces = if crossed && label.w > 0.0 { self.plate(plate) } else { Vec::new() };
        let mut left = label.x;
        if let Some(number) = message.number {
            let w = badge(self.measure, number);
            let tall = room(self.measure, &message.text, Font::LABEL, Some(WRAP)).1;
            let middle =
                if tall > 0.0 { label.bottom() - tall + self.line * 0.5 } else { label.bottom() - BADGE * 0.5 };
            self.plan.badges.push((Point::new(left + w * 0.5, middle), number));
            left += w + BADGE_GAP;
        }
        // Elsewhere lines of words broken over several are centred on each other.
        let (x, across) = if hang { (left, Align::Start) } else { (f32::midpoint(left, label.right()), Align::Middle) };
        self.plan.words.push(Words {
            at: Point::new(x, label.bottom()),
            align: (across, Align::End),
            text: message.text.clone(),
            plate: pieces,
        });
        if label.w > 0.0 {
            self.extend(label.x, label.right());
        }
    }

    /// The stroke of a message's line.
    fn stroke(message: &Message) -> Stroke {
        if message.dashed { look::edge().dashed(Dash::Dashed) } else { look::edge() }
    }

    /// A message from one lifeline to another.
    fn message(&mut self, message: &Message, (w, h): (f32, f32)) {
        let (from, to) = (message.from, message.to);
        let mut line = self.y + if h > 0.0 { h + RISE } else { 4.0 };
        let head = self.heads[to];
        if message.creates {
            line = line.max(self.y + head.1 * 0.5);
        }
        let line = line.round();
        let rightward = self.x[to] > self.x[from];
        if message.wake.0 {
            self.wake(from, line - REACH);
        }
        let start = self.side(from, rightward);
        if message.wake.1 {
            self.wake(to, line - REACH);
        }
        let toward = if rightward { 1.0 } else { -1.0 };
        // A lifeline that ends with the message ends in a cross: the line stops at its arms.
        let start = if message.ends == Some(from) { self.x[from] + toward * (ARM + 2.0) } else { start };
        let mut heads = message.heads;
        let end = if message.creates {
            self.x[to] - toward * head.0 * 0.5
        } else if message.ends == Some(to) {
            if heads.1 == Head::Cross {
                heads.1 = Head::None;
            }
            self.x[to] - toward * (ARM + 2.0)
        } else {
            self.side(to, !rightward)
        };
        let points = vec![Point::new(start, line), Point::new(end, line)];
        self.plan.arrows.push((points, Self::stroke(message), heads));
        let middle = f32::midpoint(start, end);
        let label = Rect::new((middle - w * 0.5).round(), line - RISE - h, w, h);
        self.label(message, label, (self.x[from].min(self.x[to]), self.x[from].max(self.x[to])));
        self.extend(start.min(end), start.max(end));
        if message.rest {
            self.rest(from, line + REACH);
        }
        let mut bottom = line;
        if message.creates {
            self.plan.born.push((to, line));
            bottom = line + head.1 * 0.5;
            let x = self.x[to];
            self.extend(x - head.0 * 0.5, x + head.0 * 0.5);
        }
        if let Some(member) = message.ends {
            self.end(member, line);
        }
        self.y = bottom + GAP;
        self.mark = line + REACH;
    }

    /// A message to the sender itself: a bow out from its lifeline and back.
    fn call(&mut self, message: &Message, (w, h): (f32, f32)) {
        let member = message.from;
        let top = (self.y + if h > 0.0 { h + RISE } else { 4.0 }).round();
        let bottom = top + BOW.1;
        if message.wake.0 {
            self.wake(member, top - REACH);
        }
        let start = self.side(member, true);
        if message.wake.1 {
            self.wake(member, bottom - REACH);
        }
        let end = self.side(member, true);
        let out = start.max(end) + BOW.0;
        let mut points = vec![Point::new(start, top)];
        points.extend(Scene::curve(&[
            Point::new(out - BEND, top),
            Point::new(out - BEND * 0.45, top),
            Point::new(out, top + BEND * 0.45),
            Point::new(out, top + BEND),
        ]));
        points.extend(Scene::curve(&[
            Point::new(out, bottom - BEND),
            Point::new(out, bottom - BEND * 0.45),
            Point::new(out - BEND * 0.45, bottom),
            Point::new(out - BEND, bottom),
        ]));
        points.push(Point::new(end, bottom));
        points.dedup();
        self.plan.arrows.push((points, Self::stroke(message), message.heads));
        self.label(message, Rect::new(start + LEAD, top - RISE - h, w, h), (start, start));
        self.extend(start, out);
        if message.rest {
            self.rest(member, bottom + REACH);
        }
        if let Some(ended) = message.ends {
            self.end(ended, bottom);
        }
        self.y = bottom + GAP;
        self.mark = bottom + REACH;
    }

    /// A note beside a lifeline or over one or two.
    fn note(&mut self, place: Place, text: &str, (w, h): (f32, f32)) {
        let (left, wide) = match place {
            Place::Right(member) => ((self.x[member] + NOTE_OFF).max(self.side(member, true) + NOTE_OFF - BAR.1), w),
            Place::Left(member) => {
                ((self.x[member] - NOTE_OFF).min(self.side(member, false) - NOTE_OFF + BAR.1) - w, w)
            }
            Place::Over(one, other) => {
                let (low, high) = (self.x[one].min(self.x[other]), self.x[one].max(self.x[other]));
                let reach = if one == other { 0.0 } else { NOTE_REACH };
                let wide = w.max(high - low + 2.0 * reach).round();
                ((low + high - wide) * 0.5, wide)
            }
        };
        // A note made wider than its words is wrapped at its own width, and is no taller than they need.
        let wrap = (wide - 2.0 * NOTE_PAD.0).max(NOTE_WRAP);
        let h = if wide > w {
            let tall = room(self.measure, text, Font::SMALL, Some(wrap)).1.max(Font::SMALL.size);
            (tall + 2.0 * NOTE_PAD.1).ceil().min(h)
        } else {
            h
        };
        let rect = Rect::new(left.round(), self.y, wide, h);
        self.plan.notes.push((rect, text.to_owned(), wrap));
        self.extend(rect.x, rect.right());
        self.y = rect.bottom() + GAP;
        self.mark = rect.bottom() + REACH;
    }

    /// A block's start: its tab, or the top of its band.
    fn open(&mut self, block: Block, text: &str) {
        let top = self.y.round();
        let need = if let Block::Rect(_) = block {
            self.y = top + FRAME_PAD;
            0.0
        } else {
            self.y = top + self.tab + FRAME_PAD;
            let word = room(self.measure, block.word(), Font::CAPTION, None).0;
            let words = room(self.measure, text, Font::SMALL, None).0;
            word + 2.0 * TAB_PAD.0 + if words > 0.0 { 8.0 + words + FRAME_PAD } else { 0.0 }
        };
        self.opened += 1;
        self.open.push(Opening {
            block,
            text: text.to_owned(),
            top,
            extent: None,
            dividers: Vec::new(),
            need,
            order: self.opened,
        });
    }

    /// The next case of the innermost block, under a divider.
    fn divide(&mut self, divider: Divider, text: &str) {
        let at = (self.y - 4.0).round();
        let word = room(self.measure, divider.word(), Font::CAPTION, None).0;
        let words = room(self.measure, text, Font::SMALL, None).0;
        let Some(open) = self.open.last_mut() else { return };
        open.dividers.push((at, divider, text.to_owned()));
        open.need = open.need.max(TAB_PAD.0 + word + if words > 0.0 { 8.0 + words } else { 0.0 } + FRAME_PAD);
        self.y = at + self.tab + FRAME_PAD;
    }

    /// The innermost block's end: its frame around everything in it.
    fn close(&mut self) {
        let Some(open) = self.open.pop() else { return };
        let bottom = (self.y - 4.0).round();
        let (low, high) = open.extent.unwrap_or((self.x[0], self.x[0]));
        let left = (low - FRAME_PAD).round();
        let right = (high + FRAME_PAD).max(left + open.need).round();
        let rect = Rect::new(left, open.top, right - left, bottom - open.top);
        match open.block {
            Block::Rect(paint) => self.plan.bands.push((open.order, rect, paint)),
            block => {
                // The words in its header and under its dividers stand on plates, so that no
                // lifeline or activation runs through them.
                let words = |text: &str, font| room(self.measure, text, font, None);
                let tab = words(block.word(), Font::CAPTION).0 + 2.0 * TAB_PAD.0;
                let mut plates = Vec::new();
                let (w, h) = words(&open.text, Font::SMALL);
                if w > 0.0 {
                    let at = Rect::new(rect.x + tab + 8.0, rect.y + (self.tab - h) * 0.5, w, h);
                    plates.extend(self.plate(at.grown(3.0)));
                }
                for (y, divider, text) in &open.dividers {
                    let word = words(divider.word(), Font::CAPTION);
                    let (w, h) = words(text, Font::SMALL);
                    let wide = word.0 + if w > 0.0 { 8.0 + w } else { 0.0 };
                    let at = Rect::new(rect.x + TAB_PAD.0, y + (self.tab - h.max(word.1)) * 0.5, wide, h.max(word.1));
                    plates.extend(self.plate(at.grown(3.0)));
                }
                self.plan.frames.push(Frame { rect, block, text: open.text, dividers: open.dividers, plates });
            }
        }
        self.extend(rect.x, rect.right());
        // An activation a `deactivate` ends after the block ends at the block's last message.
        self.y = bottom + GAP;
    }

    /// Ends `member`'s lifeline at `y`, and every activation it has open.
    fn end(&mut self, member: usize, y: f32) {
        while !self.bars[member].is_empty() {
            self.rest(member, y);
        }
        self.plan.ended.push((member, y));
        self.extend(self.x[member] - ARM, self.x[member] + ARM);
    }
}

impl Sequence {
    /// What the nth `box` is filled with: the colour it asks for, laid faintly, or its own among
    /// the boxes.
    fn box_ground(&self, nth: usize) -> Paint {
        self.groups.get(nth).and_then(|group| group.paint).map_or_else(|| look::group_ground(nth), laid)
    }
}

impl Chart for Sequence {
    fn layout(&self, measure: &dyn Measure, _: f32) -> Scene {
        if self.members.is_empty() {
            return Scene::default();
        }
        let heads = self.heads(measure);
        let spans = self.spans(measure, &heads);
        let sizes = self.sizes(measure);
        let x = self.columns(measure, &spans, &sizes);
        let row = heads.iter().map(|head| head.1).fold(0.0, f32::max);
        let caption = self.groups.iter().map(|group| look::caption(measure, &group.title).1).fold(0.0, f32::max);
        // How far each `box` reaches across; down, it reaches to the foot, known only at the end.
        let across: Vec<Option<(f32, f32)>> = (0..self.groups.len())
            .map(|group| {
                let inside = (0..self.members.len()).filter(|&member| self.members[member].group == Some(group));
                inside.fold(None, |reach: Option<(f32, f32)>, member| {
                    let (left, right) = (x[member] - spans[member].0 * 0.5, x[member] + spans[member].0 * 0.5);
                    Some(reach.map_or((left, right), |(low, high)| (low.min(left), high.max(right))))
                })
            })
            .collect();
        let top = -(GROUP_PAD + if caption > 0.0 { caption + 8.0 } else { 0.0 });
        let rough: Vec<(Rect, Paint)> = (across.iter().enumerate())
            .filter_map(|(nth, reach)| {
                let (low, high) = (*reach)?;
                Some((Rect::new(low - GROUP_PAD, top, high - low + 2.0 * GROUP_PAD, 1.0e9), self.box_ground(nth)))
            })
            .collect();
        let mut walk = Walk {
            measure,
            x: &x,
            heads: &heads,
            groups: &rough,
            tab: (measure.text("loop", Font::CAPTION, None).1 + 2.0 * TAB_PAD.1).ceil(),
            line: measure.text("0", Font::LABEL, None).1,
            y: row + HEAD_GAP,
            mark: row + HEAD_GAP,
            bars: vec![Vec::new(); self.members.len()],
            open: Vec::new(),
            opened: 0,
            plan: Plan::default(),
        };
        for (event, size) in self.events.iter().zip(&sizes) {
            walk.event(event, *size);
        }
        // Whatever is still open ends where the steps do.
        while !walk.open.is_empty() {
            walk.close();
        }
        let last = walk.y - GAP + REACH;
        for member in 0..self.members.len() {
            while !walk.bars[member].is_empty() {
                walk.rest(member, last);
            }
        }
        let foot = (walk.y - GAP + HEAD_GAP).round();
        let tab = walk.tab;
        let plan = std::mem::take(&mut walk.plan);
        let mut scene = Scene::default();
        let shown = Shown { chart: self, x: &x, heads: &heads, row, foot, again: foot > TALL };
        shown.groups(&mut scene, &across, top);
        shown.draw(&mut scene, measure, plan, tab);
        scene
    }
}

/// What the drawing needs to know of a laid-out diagram.
struct Shown<'a> {
    chart: &'a Sequence,
    x: &'a [f32],
    heads: &'a [(f32, f32)],
    /// How tall the row of participants at the top is.
    row: f32,
    /// Where the lifelines end.
    foot: f32,
    /// Whether the participants are shown again at the foot.
    again: bool,
}

/// A colour a diagram asks for as a ground: laid faintly, so that what happens on it is read.
fn laid(paint: Paint) -> Paint {
    match paint {
        Paint::Rgb(r, g, b) => Paint::Wash(r, g, b),
        other => other,
    }
}

impl Shown<'_> {
    /// The `box`es around participants, from their titles down to the foot.
    fn groups(&self, scene: &mut Scene, across: &[Option<(f32, f32)>], top: f32) {
        let bottom = self.foot + if self.again { self.row } else { 0.0 } + GROUP_PAD;
        for (nth, (group, reach)) in self.chart.groups.iter().zip(across).enumerate() {
            let Some((low, high)) = *reach else { continue };
            let rect = Rect::new(low - GROUP_PAD, top.round(), high - low + 2.0 * GROUP_PAD, bottom - top.round());
            scene.rect(rect, 10.0, self.chart.box_ground(nth), look::guide());
            let at = Point::new(rect.x + GROUP_PAD, rect.y + 8.0);
            scene.text_at(at, (Align::Start, Align::Start), group.title.clone(), Font::CAPTION, Role::Faint, None);
        }
    }

    /// Everything placed, the undermost first.
    fn draw(&self, scene: &mut Scene, measure: &dyn Measure, mut plan: Plan, tab: f32) {
        plan.bands.sort_by_key(|(order, ..)| *order);
        // A band is a ground for what happens on it: its colour laid faintly, without an outline.
        for (_, rect, paint) in &plan.bands {
            let stroke = if matches!(paint, Paint::Rgb(..)) { Stroke::NONE } else { look::guide() };
            scene.rect(*rect, FRAME_RADIUS, laid(*paint), stroke);
        }
        self.lifelines(scene, &plan);
        for frame in &plan.frames {
            scene.rect(frame.rect, FRAME_RADIUS, Paint::None, look::guide());
            for (y, ..) in &frame.dividers {
                let (left, right) = (frame.rect.x, frame.rect.right());
                scene.line(vec![Point::new(left, *y), Point::new(right, *y)], look::guide().dashed(Dash::Dashed));
            }
        }
        plan.bars.sort_by_key(|(_, level)| *level);
        for (rect, _) in &plan.bars {
            scene.rect(*rect, 2.0, Role::Node, look::outline());
        }
        for frame in &plan.frames {
            tabbed(scene, measure, frame, tab);
        }
        for (points, stroke, heads) in std::mem::take(&mut plan.arrows) {
            scene.arrow(points, stroke, heads);
        }
        for (rect, text, wrap) in &plan.notes {
            scene.rect(*rect, 4.0, Role::Group, look::guide());
            let align = (Align::Middle, Align::Middle);
            scene.text_at(rect.center(), align, text.clone(), Font::SMALL, Role::Ink, Some(*wrap));
        }
        for words in std::mem::take(&mut plan.words) {
            let radius = if words.plate.len() == 1 { 4.0 } else { 0.0 };
            for (rect, paint) in words.plate {
                scene.rect(rect, radius, paint, Stroke::NONE);
            }
            scene.text_at(words.at, words.align, words.text, Font::LABEL, Role::Ink, Some(WRAP));
        }
        self.heads(scene, &plan);
        for &(member, y) in &plan.ended {
            let x = self.x[member];
            let stroke = Stroke::new(Role::Edge, 1.5);
            scene.line(vec![Point::new(x - ARM, y - ARM), Point::new(x + ARM, y + ARM)], stroke);
            scene.line(vec![Point::new(x - ARM, y + ARM), Point::new(x + ARM, y - ARM)], stroke);
        }
        for (at, number) in std::mem::take(&mut plan.badges) {
            let w = badge(measure, number);
            scene.rect(Rect::around(at, (w, BADGE)), BADGE * 0.5, Role::Solid, Stroke::NONE);
            scene.text(at, written(number), Font::CAPTION, Role::OnSolid);
        }
    }

    /// Each participant's lifeline: from its head, or from where it is made, to the foot, or to
    /// where it ends.
    fn lifelines(&self, scene: &mut Scene, plan: &Plan) {
        for (member, &x) in self.x.iter().enumerate() {
            let born = plan.born.iter().find(|(born, _)| *born == member).map(|(_, y)| y + self.heads[member].1 * 0.5);
            let start = born.unwrap_or(self.row);
            let end = plan.ended.iter().find(|(ended, _)| *ended == member).map_or(self.foot, |(_, y)| *y);
            if end > start {
                scene.line(vec![Point::new(x, start), Point::new(x, end)], look::guide().dashed(Dash::Dashed));
            }
        }
    }

    /// The participants: at the top, where a message makes them, and at the foot again.
    fn heads(&self, scene: &mut Scene, plan: &Plan) {
        for (member, shown) in self.chart.members.iter().enumerate() {
            let (w, h) = self.heads[member];
            let x = self.x[member] - w * 0.5;
            match plan.born.iter().find(|(born, _)| *born == member) {
                Some(&(_, y)) => head(scene, shown, Rect::new(x, (y - h * 0.5).round(), w, h)),
                None => head(scene, shown, Rect::new(x, self.row - h, w, h)),
            }
            let ended = plan.ended.iter().any(|(ended, _)| *ended == member);
            if self.again && !ended {
                head(scene, shown, Rect::new(x, self.foot, w, h));
            }
        }
    }
}

/// A participant in `rect`: a box with its name, or a small person over it.
fn head(scene: &mut Scene, member: &Member, rect: Rect) {
    match member.figure {
        Figure::Box => look::node(scene, rect, &member.text, Font::STRONG),
        Figure::Actor => {
            let (x, top) = (rect.center().x.round(), rect.y);
            let stroke = Stroke::new(Role::Stroke, 1.25);
            let at = |dx: f32, dy: f32| Point::new(x + dx, top + dy);
            scene.line(vec![at(0.0, 12.0), at(0.0, 25.0)], stroke);
            scene.line(vec![at(-10.0, 17.0), at(10.0, 17.0)], stroke);
            scene.line(vec![at(-8.0, FIGURE.1), at(0.0, 25.0), at(8.0, FIGURE.1)], stroke);
            scene.rect(Rect::new(x - 6.0, top, 12.0, 12.0), 6.0, Role::Node, stroke);
            let at = Point::new(x, top + FIGURE.1 + 6.0);
            let align = (Align::Middle, Align::Start);
            scene.text_at(at, align, member.text.clone(), Font::STRONG, Role::Ink, Some(look::WRAP));
        }
    }
}

/// A block's tab in its top left corner, with its word, its condition beside it, and the label
/// of each of its cases under its divider.
fn tabbed(scene: &mut Scene, measure: &dyn Measure, frame: &Frame, tab: f32) {
    let rect = frame.rect;
    let word = frame.block.word();
    let w = (measure.text(word, Font::CAPTION, None).0 + 2.0 * TAB_PAD.0).round();
    let (left, top) = (rect.x, rect.y);
    // Its top left corner follows the frame's; its lower right one is cut off.
    let corner = Rect::new(left, top, 2.0 * FRAME_RADIUS, 2.0 * FRAME_RADIUS);
    let mut arc: Vec<Point> = look::rounded(corner, FRAME_RADIUS)
        .into_iter()
        .filter(|point| point.x <= left + FRAME_RADIUS + 0.01 && point.y <= top + FRAME_RADIUS + 0.01)
        .collect();
    arc.sort_by(|a, b| b.y.total_cmp(&a.y));
    arc.dedup();
    let mut points = vec![Point::new(left, top + tab)];
    points.extend(arc);
    points.extend([
        Point::new(left + w, top),
        Point::new(left + w, top + tab - CUT),
        Point::new(left + w - CUT, top + tab),
    ]);
    scene.polygon(points, Role::Group, look::guide());
    for (plate, paint) in &frame.plates {
        scene.rect(*plate, 0.0, *paint, Stroke::NONE);
    }
    let middle = top + tab * 0.5;
    let start = (Align::Start, Align::Middle);
    scene.text_at(Point::new(left + TAB_PAD.0, middle), start, word, Font::CAPTION, Role::Faint, None);
    scene.text_at(Point::new(left + w + 8.0, middle), start, frame.text.clone(), Font::SMALL, Role::Muted, None);
    for (y, divider, text) in &frame.dividers {
        let middle = y + tab * 0.5;
        let word = divider.word();
        scene.text_at(Point::new(left + TAB_PAD.0, middle), start, word, Font::CAPTION, Role::Faint, None);
        let after = measure.text(word, Font::CAPTION, None).0 + 8.0;
        scene.text_at(
            Point::new(left + TAB_PAD.0 + after, middle),
            start,
            text.clone(),
            Font::SMALL,
            Role::Muted,
            None,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Item, Roughly};

    #[test]
    fn words_in_a_coloured_band_stand_on_its_colour() {
        // The words reach over B's lifeline, so they stand on a plate: a grey one would show as
        // a patch on the band.
        let text =
            "participant A\nparticipant B\nparticipant C\nrect rgb(10, 20, 30)\nA->>C: over the one between\nend";
        let scene = read(text).0.layout(&Roughly, 800.0);
        let fills = |paint: Paint| {
            scene.items.iter().filter(|item| matches!(item, Item::Rect { fill, .. } if *fill == paint)).count()
        };
        assert_eq!(fills(Paint::Wash(10, 20, 30)), 2, "the band and the plate");
        assert_eq!(fills(Paint::Role(Role::Group)), 0);
    }

    fn read(text: &str) -> (Sequence, Vec<crate::Problem>) {
        let lines: Vec<crate::Line> = text
            .lines()
            .enumerate()
            .filter(|(_, line)| !line.trim().is_empty())
            .map(|(index, line)| crate::Line { number: index + 1, indent: 0, text: line.trim() })
            .collect();
        let mut source = Source { header: "", lines, problems: Vec::new() };
        let mut reader = Reader::default();
        for line in std::mem::take(&mut source.lines) {
            for statement in statements(line.text) {
                if let Err(problem) = reader.statement(statement) {
                    source.problem(line.number, problem);
                }
            }
        }
        for problem in reader.finish() {
            source.problem(0, problem);
        }
        (reader.chart, source.problems)
    }

    fn messages(chart: &Sequence) -> Vec<&Message> {
        chart
            .events
            .iter()
            .filter_map(|event| if let Event::Message(message) = event { Some(message) } else { None })
            .collect()
    }

    /// Where each word stands, as `measure` sizes it.
    fn word_boxes(scene: &Scene) -> Vec<(String, Rect)> {
        scene
            .items
            .iter()
            .filter(|item| matches!(item, Item::Text { .. }))
            .filter_map(|item| {
                let one = Scene { items: vec![item.clone()], ..Scene::default() };
                let Item::Text { text, .. } = item else { return None };
                Some((text.clone(), one.bounds(&Roughly)?))
            })
            .collect()
    }

    #[test]
    fn participants_are_read_in_the_order_they_first_appear() {
        let (chart, problems) = read(
            "participant B as The back end\nactor U as User<br/>on a phone\nU->>A: hi\nparticipant A as Alpha\n\
             participant D@{ \"type\": \"actor\" }\nbox rgb(10, 20, 30) Inside\nparticipant E\nend\nbox Plain title\nparticipant F\nend\n\
             box transparent\nparticipant G\nend\ncreate participant H\nA->>H: make\ndestroy H\nH-xA: gone\ntitle: The flow",
        );
        assert_eq!(problems, []);
        let shown: Vec<(&str, &str, Figure, Option<usize>)> =
            chart.members.iter().map(|m| (m.id.as_str(), m.text.as_str(), m.figure, m.group)).collect();
        assert_eq!(
            shown,
            [
                ("B", "The back end", Figure::Box, None),
                ("U", "User\non a phone", Figure::Actor, None),
                ("A", "Alpha", Figure::Box, None),
                ("D", "D", Figure::Actor, None),
                ("E", "E", Figure::Box, Some(0)),
                ("F", "F", Figure::Box, Some(1)),
                ("G", "G", Figure::Box, Some(2)),
                ("H", "H", Figure::Box, None),
            ]
        );
        let groups: Vec<(&str, Option<Paint>)> = chart.groups.iter().map(|g| (g.title.as_str(), g.paint)).collect();
        assert_eq!(groups, [("Inside", Some(Paint::Rgb(10, 20, 30))), ("Plain title", None), ("", None)]);
        assert_eq!(chart.title, "The flow");
        let made = messages(&chart);
        assert!(chart.members[7].created && made[1].creates && made[2].ends == Some(7));
    }

    #[test]
    fn every_arrow_is_read_with_its_line_and_its_heads() {
        let arrow = |written: &str| {
            let (chart, problems) = read(&format!("A{written}B: words: and more"));
            assert_eq!(problems, [], "{written}");
            let message = messages(&chart)[0].clone();
            assert_eq!((message.from, message.to, message.text.as_str()), (0, 1, "words: and more"), "{written}");
            (message.dashed, message.heads)
        };
        assert_eq!(arrow("->>"), (false, (Head::None, Head::Arrow)));
        assert_eq!(arrow("-->>"), (true, (Head::None, Head::Arrow)));
        assert_eq!(arrow("->"), (false, (Head::None, Head::None)));
        assert_eq!(arrow("-->"), (true, (Head::None, Head::None)));
        assert_eq!(arrow("-x"), (false, (Head::None, Head::Cross)));
        assert_eq!(arrow("--x"), (true, (Head::None, Head::Cross)));
        assert_eq!(arrow("-)"), (false, (Head::None, Head::Open)));
        assert_eq!(arrow("--)"), (true, (Head::None, Head::Open)));
        assert_eq!(arrow("<<->>"), (false, (Head::Arrow, Head::Arrow)));
        assert_eq!(arrow(" <<-->> "), (true, (Head::Arrow, Head::Arrow)));
        // Names with a dash in them, a message to itself, and one with no words.
        let (chart, problems) = read("Web-App->>Web-App: think\nWeb-App-->>API\nAPI->>API");
        assert_eq!(problems, []);
        let ends: Vec<(usize, usize, &str)> =
            messages(&chart).iter().map(|m| (m.from, m.to, m.text.as_str())).collect();
        assert_eq!(ends, [(0, 0, "think"), (0, 1, ""), (1, 1, "")]);
        assert_eq!(chart.members[0].id, "Web-App");
    }

    #[test]
    fn what_mermaids_docs_add_to_a_participant_and_a_message_is_read() {
        // The alias inside the attributes, which `as` overrides.
        let (chart, problems) = read(
            "participant API@{ \"type\": \"boundary\", \"alias\": \"Public API\" }\n\
             participant DB@{ \"type\": \"database\", \"alias\": \"Inner\" } as Outer\n\
             A()->>()API: to the middle\nAPI()-->>+A: back",
        );
        assert_eq!(problems, []);
        let names: Vec<(&str, &str)> = chart.members.iter().map(|m| (m.id.as_str(), m.text.as_str())).collect();
        assert_eq!(names, [("API", "Public API"), ("DB", "Outer"), ("A", "A")]);
        let (typed, _) = read("actor DB@{ \"type\": \"database\" } as Store\nparticipant U@{ \"type\": \"actor\" }");
        let figures: Vec<Figure> = typed.members.iter().map(|m| m.figure).collect();
        assert_eq!(figures, [Figure::Box, Figure::Actor], "the type wins over the word");
        let ends: Vec<(usize, usize, bool)> = messages(&chart).iter().map(|m| (m.from, m.to, m.wake.1)).collect();
        assert_eq!(ends, [(2, 0, false), (0, 2, true)]);
        // A character's code ends with a `;` that ends no statement.
        let (chart, problems) = read("A->>B: I #9829; you #59; more; B->>A: ok");
        assert_eq!(problems, []);
        let words: Vec<&str> = messages(&chart).iter().map(|m| m.text.as_str()).collect();
        assert_eq!(words, ["I \u{2665} you ; more", "ok"]);
        // Half arrowheads, either way, and numbers that count in parts.
        let (chart, problems) = read("autonumber 1.5 0.25\nA-|\\B: a\nA--//B: b\nA/|-B: c\nA//--B: d\nA->>B: e");
        assert_eq!(problems, []);
        let all = messages(&chart);
        let heads: Vec<(bool, (Head, Head))> = all.iter().map(|m| (m.dashed, m.heads)).collect();
        assert_eq!(
            heads,
            [
                (false, (Head::None, Head::Arrow)),
                (true, (Head::None, Head::Open)),
                (false, (Head::Arrow, Head::None)),
                (true, (Head::Open, Head::None)),
                (false, (Head::None, Head::Arrow)),
            ]
        );
        let numbers: Vec<String> = all.iter().filter_map(|m| m.number).map(written).collect();
        assert_eq!(numbers, ["1.5", "1.75", "2", "2.25", "2.5"]);
    }

    #[test]
    fn activations_notes_numbers_and_blocks_are_read() {
        let (chart, problems) = read(
            "autonumber 10 5\nA->>+B: one\nB-->>-A: two\nA->>B: three\nactivate B\nactivate A\ndeactivate A\n\
             autonumber off\nNote right of A: r\nnote LEFT OF B: l\nNote over A: o\nNote over A, B: both\n\
             loop every second\nalt yes\nA->>B: x\nelse no\nA->>B: y\nend\nend\nopt maybe\npar one\nand two\nend\nend\n\
             critical c\noption o\nend\nbreak b\nend\nrect rgba(0, 0, 255, 0.1)\nA->>B: z\nend\ndeactivate B",
        );
        assert_eq!(problems, []);
        let all = messages(&chart);
        let numbers: Vec<Option<u32>> = all.iter().map(|m| m.number).collect();
        assert_eq!(numbers, [Some(1000), Some(1500), Some(2000), None, None, None], "in hundredths");
        assert_eq!((all[0].wake, all[0].rest), ((false, true), false));
        assert_eq!((all[1].wake, all[1].rest), ((false, false), true));
        // `activate` right after a message to or from the one it names starts with it; else it is a step.
        assert_eq!(all[2].wake, (true, true));
        assert!(chart.events.contains(&Event::Deactivate(0)) && !chart.events.contains(&Event::Activate(0)));
        assert_eq!(read("A->>B: x\nactivate C").0.events.last(), Some(&Event::Activate(2)));
        let notes: Vec<Place> = chart
            .events
            .iter()
            .filter_map(|event| if let Event::Note { place, .. } = event { Some(*place) } else { None })
            .collect();
        assert_eq!(notes, [Place::Right(0), Place::Left(1), Place::Over(0, 0), Place::Over(0, 1)]);
        let blocks: Vec<String> = chart
            .events
            .iter()
            .filter_map(|event| match event {
                Event::Open { block, text } => Some(format!("{} {text}", block.word())),
                Event::Divide { divider, text } => Some(format!("{} {text}", divider.word())),
                Event::Close => Some("end".to_owned()),
                _ => None,
            })
            .collect();
        assert_eq!(
            blocks,
            [
                "loop every second",
                "alt yes",
                "else no",
                "end",
                "end",
                "opt maybe",
                "par one",
                "and two",
                "end",
                "end",
                "critical c",
                "option o",
                "end",
                "break b",
                "end",
                " ",
                "end"
            ]
        );
        assert!(chart.events.contains(&Event::Open { block: Block::Rect(Paint::Rgb(0, 0, 255)), text: String::new() }));
    }

    #[test]
    fn what_makes_no_sense_is_said_and_the_rest_is_drawn() {
        let (chart, problems) = read(
            "A->>B: fine\nthis is no message\nNote beside A: lost\nend\nelse alone\ndeactivate A\nautonumber x\n\
             rect nocolour\nA->>B: in a band\nend\ncreate thing X\nB-->>-A: not active\n->>B: nobody\nloop open",
        );
        let lines: Vec<usize> = problems.iter().map(|problem| problem.line).collect();
        assert_eq!(lines, [2, 3, 4, 5, 6, 7, 8, 11, 12, 13, 0], "{problems:?}");
        assert!(problems[0].text.contains("did not understand"));
        assert!(problems.last().is_some_and(|problem| problem.text.contains("never ended")));
        // What was understood is all there, and the block left open is closed.
        assert_eq!(messages(&chart).len(), 3);
        assert_eq!(chart.events.last(), Some(&Event::Close));
        assert!(chart.layout(&Roughly, 800.0).items.len() > 10);
        // A creation and a destruction nothing comes of are said too.
        let (_, problems) = read("create participant X\ndestroy A\nbox Open\nparticipant B");
        assert_eq!(problems.len(), 3, "{problems:?}");
    }

    #[test]
    fn hostile_text_never_breaks_it() {
        let many =
            (0..5000).fold(String::new(), |text, n| text + &format!("P{} ->> P{}: m{n}\n", n % 300, (n + 1) % 300));
        let (large, problems) = read(&many);
        assert!(large.members.len() <= MOST && large.events.len() <= STEPS && !problems.is_empty());
        let deep = format!("{}A->>B: deep\n{}", "loop again\n".repeat(400), "end\n".repeat(400));
        let (nested, problems) = read(&deep);
        assert!(problems.len() == 1 && nested.events.iter().filter(|event| **event == Event::Close).count() == DEEPEST);
        let unclosed = "alt x\n".repeat(400);
        for text in [
            many.as_str(),
            deep.as_str(),
            unclosed.as_str(),
            "",
            "->>",
            "A->>",
            ":::",
            "Note over",
            "Note over ,",
            "autonumber 4294967295\nA->>B: a\nA->>B: b",
            "activate\nend\nend\nbox\nbox\nrect\nend",
            "é->>ü: 🎉 ünïcödé\nNote over é,ü: 日本語のテキスト\nü->>ü: ↻",
            "A->>B: <br/><br/><br/>\nNote right of B:",
            "create participant A\nA->>A: me\ndestroy A\nA-xA: gone",
        ] {
            let (chart, _) = read(text);
            let scene = chart.layout(&Roughly, 800.0);
            assert!(scene.width.is_finite() && scene.height.is_finite(), "{text:.40}");
            if let Some(bounds) = scene.bounds(&Roughly) {
                assert!(bounds.w.is_finite() && bounds.h.is_finite() && bounds.w < 1.0e6, "{text:.40}");
            }
        }
    }

    #[test]
    fn nothing_overlaps_and_frames_hold_what_is_in_them() {
        for sample in [
            include_str!("../samples/seq-1-login.mmd"),
            include_str!("../samples/seq-2-retries.mmd"),
            include_str!("../samples/seq-3-payment.mmd"),
            include_str!("../samples/seq-4-everything.mmd"),
            include_str!("../samples/seq-5-large.mmd"),
            include_str!("../samples/seq-6-tiny.mmd"),
        ] {
            let diagram = crate::parse(sample).unwrap();
            assert_eq!(diagram.problems, [], "{sample:.60}");
            let scene = diagram.layout(&Roughly, 800.0);
            let all = Rect::new(0.0, 0.0, scene.width, scene.height);
            assert!(all.holds(scene.bounds(&Roughly).unwrap(), 0.01));
            // No words lie over other words, nor does a message's line run through them.
            let words = word_boxes(&scene);
            for (index, (text, rect)) in words.iter().enumerate() {
                for (other, near) in &words[index + 1..] {
                    assert!(!rect.grown(-0.5).overlaps(near.grown(-0.5)), "{text:?} over {other:?} in {sample:.40}");
                }
            }
            for item in &scene.items {
                let Item::Line { points, stroke } = item else { continue };
                if stroke.paint != Paint::Role(Role::Edge) {
                    continue;
                }
                for pair in points.windows(2) {
                    let span = Rect::new(pair[0].x.min(pair[1].x), pair[0].y.min(pair[1].y), 0.0, 0.0)
                        .union(Rect::new(pair[0].x.max(pair[1].x), pair[0].y.max(pair[1].y), 0.0, 0.0));
                    for (text, rect) in &words {
                        let rect = rect.grown(-1.0);
                        let touches = span.x <= rect.right()
                            && rect.x <= span.right()
                            && span.y <= rect.bottom()
                            && rect.y <= span.bottom();
                        assert!(!touches, "a line runs through {text:?} in {sample:.40}");
                    }
                }
            }
        }
    }

    #[test]
    fn messages_meet_their_lifelines_and_blocks_frame_them() {
        let chart = crate::parse(
            "sequenceDiagram\nparticipant A\nparticipant B\nloop Every minute\nA->>+B: ping with a rather long label\nB-->>-A: pong\nend",
        )
        .unwrap();
        let scene = chart.layout(&Roughly, 800.0);
        let lines: Vec<&Vec<Point>> = scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Line { points, stroke } if stroke.paint == Paint::Role(Role::Edge) => Some(points),
                _ => None,
            })
            .collect();
        let lifelines: Vec<f32> = scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Line { points, stroke }
                    if stroke.dash == Dash::Dashed
                        && stroke.paint == Paint::Role(Role::Grid)
                        && (points[0].x - points[1].x).abs() < 0.01 =>
                {
                    Some(points[0].x)
                }
                _ => None,
            })
            .collect();
        assert_eq!(lifelines.len(), 2);
        // The ping lands on B's bar, which stands on B's lifeline; the pong leaves from it.
        let bar = scene
            .items
            .iter()
            .find_map(|item| match item {
                Item::Rect { rect, fill: Paint::Role(Role::Node), .. } if (rect.w - BAR.0).abs() < 0.01 => Some(*rect),
                _ => None,
            })
            .unwrap();
        assert!((bar.center().x - lifelines[1]).abs() < 0.01);
        let (sent, answer) = (lines[0], lines[1]);
        assert!((sent[0].x - lifelines[0]).abs() < 0.01 && sent[1].x <= bar.x + 0.01 && sent[1].x > bar.x - 10.0);
        assert!((answer[0].x - bar.x).abs() < 0.01 && answer[0].y > bar.y && answer[0].y < bar.bottom());
        // The frame holds both messages and their words, with room to spare.
        let frame = scene
            .items
            .iter()
            .find_map(|item| match item {
                Item::Rect { rect, fill: Paint::None, .. } => Some(*rect),
                _ => None,
            })
            .unwrap();
        for (text, rect) in word_boxes(&scene) {
            if text.starts_with("ping") || text == "pong" {
                assert!(frame.grown(-8.0).holds(rect, 0.0), "{text}");
            }
        }
        for line in lines {
            assert!(line.iter().all(|point| frame.grown(-8.0).holds(Rect::new(point.x, point.y, 0.0, 0.0), 0.0)));
        }
    }

    #[test]
    fn a_tall_diagram_shows_its_participants_again_at_the_foot() {
        let names = |text: &str| {
            let scene = crate::parse(text).unwrap().layout(&Roughly, 800.0);
            scene.items.iter().filter(|item| matches!(item, Item::Text { text, .. } if text == "Alice")).count()
        };
        assert_eq!(names("sequenceDiagram\nAlice->>Bob: hi"), 1);
        assert_eq!(names(&format!("sequenceDiagram\n{}", "Alice->>Bob: hi\n".repeat(20))), 2);
    }
}
