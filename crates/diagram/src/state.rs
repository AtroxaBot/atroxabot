//! State diagrams (`stateDiagram`, `stateDiagram-v2`): states joined by the transitions between
//! them, each composite state with a start and an end of its own, choices, forks and joins, and
//! notes beside the states they are about.
//!
//! What is read: states by their name, `state "Words" as name` and `name : description` (as in
//! Mermaid the first words a state is given stand in its box in place of its name, and those
//! after them go under a rule); `[*]` as the start of whatever it stands in when a transition leaves it, and as the
//! end when one arrives; transitions `A --> B` with words after a `:`; composite states
//! `state Name { … }` nested (as deep as [`DEEPEST`]), parted into regions that run at once by
//! `--`; `state c <<choice>>`, `<<fork>>` and `<<join>>`; `note left of A : words` and the block
//! that ends with `end note`; `direction` for the diagram and inside a composite; `classDef`,
//! `class`, `:::` and `style`. `hide empty description`, `scale` and `click` are passed over.

use std::collections::HashMap;

use crate::graph::{Direction, Edge, End, Graph, Group, Node};
use crate::look;
use crate::note::{self, Aside};
use crate::scene::{Align, Dash, Font, Head, Measure, Paint, Point, Rect, Role, Scene, Stroke};
use crate::text::{self, Styling};
use crate::{Chart, Source};

/// The most states drawn, and twice as many transitions: a larger diagram is cut off, and says so.
const MOST: usize = 400;
/// The deepest composite states are nested: what is deeper is drawn in the deepest there is.
const DEEPEST: usize = 12;
/// The most regions one composite state is parted into.
const REGIONS: usize = 12;
/// How large the start's dot is across.
const DOT: f32 = 14.0;
/// How large the end's ring is across.
const RING: f32 = 18.0;
/// How large a choice's diamond is, corner to corner.
const CHOICE: f32 = 26.0;
/// A fork's or a join's bar: how long it is at least, and how thick.
const BAR: (f32, f32) = (72.0, 6.0);
/// Room on a bar for each line that meets it.
const BAR_PER_LINE: f32 = 16.0;
/// Between a state's name and the rule under it, and between the rule and its description.
const RULE: f32 = 7.0;

/// What a state is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    /// A state by its name, perhaps with a description.
    Plain,
    /// Where what it stands in starts: `[*]` that a transition leaves.
    Start,
    /// Where it ends: `[*]` that a transition arrives at.
    End,
    /// A choice between ways on (`<<choice>>`).
    Choice,
    /// Where one way parts into several that run at once (`<<fork>>`).
    Fork,
    /// Where those come together again (`<<join>>`).
    Join,
}

/// Which side of a state a note stands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

/// A state, as the text says it.
#[derive(Debug, Clone, PartialEq)]
struct StateDef {
    /// The name the text calls it by.
    id: String,
    /// The words it shows.
    name: String,
    /// Its description, a line for each time it is given.
    description: String,
    kind: Kind,
    /// The composite state (or the region of one) it stands in, by its place in the groups.
    scope: Option<usize>,
    /// The group it is drawn as, when it holds states of its own.
    composite: Option<usize>,
    classes: Vec<String>,
    styling: Styling,
    /// Its notes: on its left, and on its right.
    notes: [String; 2],
}

/// A composite state, or one of the regions it is parted into.
#[derive(Debug, Clone, PartialEq)]
struct GroupDef {
    /// The state it draws, or `None` for a region.
    state: Option<usize>,
    /// The group it stands in.
    parent: Option<usize>,
    /// The way it flows, where the text says.
    direction: Option<Direction>,
    /// The regions it is parted into, if it is.
    regions: Vec<usize>,
}

/// A transition from one state to another.
#[derive(Debug, Clone, PartialEq)]
struct Transition {
    from: usize,
    to: usize,
    text: String,
}

/// A state diagram, read.
#[derive(Debug, Default)]
struct StateChart {
    direction: Direction,
    states: Vec<StateDef>,
    groups: Vec<GroupDef>,
    transitions: Vec<Transition>,
}

/// Reads a state diagram.
pub(crate) fn parse(source: &mut Source) -> Box<dyn Chart> {
    Box::new(read(source))
}

/// Reads a state diagram's lines.
fn read(source: &mut Source) -> StateChart {
    let mut chart =
        StateChart { direction: Direction::named(source.header).unwrap_or_default(), ..StateChart::default() };
    let mut reader = Reader::default();
    let lines = std::mem::take(&mut source.lines);
    for line in &lines {
        if let Err(problem) = reader.statement(line.text, line.number, &mut chart) {
            source.problem(line.number, problem);
        }
    }
    let last = lines.last().map_or(1, |line| line.number);
    if let Some(note) = reader.note.take() {
        source.problem(note.line, "a note that is never ended with end note");
        // That it never ends is what is said, not that there was no room for all of it.
        let _ = note.keep(&mut chart);
    }
    if reader.open.iter().any(Option::is_some) {
        source.problem(last, "a composite state that is never closed with }");
    }
    if chart.states.len() >= MOST || chart.transitions.len() >= 2 * MOST {
        source.problem(last, format!("only the first {MOST} states and {} transitions are drawn", 2 * MOST));
    }
    reader.finish(&mut chart);
    chart
}

/// A note that is being read, line by line, until `end note`.
struct OpenNote {
    state: usize,
    side: Side,
    lines: Vec<String>,
    line: usize,
}

impl OpenNote {
    /// Gives its state its words, as far as there is room for them.
    fn keep(self, chart: &mut StateChart) -> Result<(), String> {
        let words = note_of(chart, self.state, self.side);
        self.lines.iter().try_for_each(|line| text::add_line(words, line))
    }
}

/// What is known while a state diagram is read.
#[derive(Default)]
struct Reader {
    /// Each state's place in the diagram, by its name.
    named: HashMap<String, usize>,
    /// The composite states that are open, the innermost last: `None` for one that holds
    /// nothing of its own (nested too deep, or no state), whose lines go to the one around it.
    open: Vec<Option<usize>>,
    /// The start and the end of each composite or region (by its group) and of the diagram.
    ends: HashMap<(Option<usize>, Kind), usize>,
    /// What each `classDef` asks for.
    classes: HashMap<String, Styling>,
    /// What `style` asks for, by a state's name: laid over its classes.
    styles: Vec<(String, Styling)>,
    /// A note being read.
    note: Option<OpenNote>,
}

impl Reader {
    fn statement(&mut self, statement: &str, number: usize, chart: &mut StateChart) -> Result<(), String> {
        if let Some(note) = &mut self.note {
            if statement == "end note" {
                if let Some(note) = self.note.take() {
                    return note.keep(chart);
                }
            } else {
                note.lines.push(text::label(statement));
            }
            return Ok(());
        }
        let (word, rest) = statement.split_once(char::is_whitespace).unwrap_or((statement, ""));
        let rest = rest.trim();
        match word {
            "}" if rest.is_empty() => {
                self.open.pop().ok_or("a } that closes no composite state")?;
            }
            "--" if rest.is_empty() => self.region(chart)?,
            "direction" => {
                let way = Direction::named(rest).ok_or_else(|| format!("{} is no direction", text::clip(rest)))?;
                match self.open.iter().rev().find_map(|open| *open) {
                    Some(group) => chart.groups[group].direction = Some(way),
                    None => chart.direction = way,
                }
            }
            "state" => self.declare(rest, chart)?,
            "note" => self.note(rest, number, chart)?,
            "classDef" => {
                let (names, properties) =
                    rest.split_once(char::is_whitespace).ok_or("a classDef needs a name and what it sets")?;
                for name in names.split(',') {
                    self.classes.insert(name.trim().to_owned(), Styling::read(properties));
                }
            }
            "class" => {
                let (ids, class) = rest.rsplit_once(char::is_whitespace).ok_or("class needs states and a class")?;
                for id in ids.split(',') {
                    let state = self.reference(id, true, chart)?;
                    chart.states[state].classes.push(class.trim().to_owned());
                }
            }
            "style" => {
                let (ids, properties) =
                    rest.split_once(char::is_whitespace).ok_or("style needs a state and what it sets")?;
                for id in ids.split(',') {
                    self.styles.push((id.trim().to_owned(), Styling::read(properties)));
                }
            }
            // What changes nothing here: a browser's link, and how Mermaid sizes its own drawing.
            "click" | "hide" | "scale" if !rest.is_empty() && !rest.starts_with(['-', ':']) => {}
            _ => self.transition(statement, chart)?,
        }
        Ok(())
    }

    /// The group that what is said now stands in: the innermost open composite's last region,
    /// or the composite itself; `None` outside every one.
    fn scope(&self, chart: &StateChart) -> Option<usize> {
        let group = self.open.iter().rev().find_map(|open| *open)?;
        chart.groups[group].regions.last().copied().or(Some(group))
    }

    /// `A --> B : words`, `A : description`, or a state by itself.
    fn transition(&mut self, statement: &str, chart: &mut StateChart) -> Result<(), String> {
        if let Some((left, right)) = statement.split_once("-->") {
            let (right, words) = labelled(right);
            if chart.transitions.len() >= 2 * MOST {
                return Err("too many transitions".to_owned());
            }
            let from = self.reference(left, true, chart)?;
            let to = self.reference(right, false, chart)?;
            chart.transitions.push(Transition { from, to, text: words.map(text::label).unwrap_or_default() });
            return Ok(());
        }
        let (id, description) = labelled(statement);
        if id == "[*]" {
            return Err("[*] stands only at either end of a transition".to_owned());
        }
        let state = self.reference(id, true, chart)?;
        if let Some(description) = description.map(text::label).filter(|words| !words.is_empty()) {
            if chart.states[state].kind != Kind::Plain {
                return Err("a choice, a fork or a join has no description".to_owned());
            }
            describe(&mut chart.states[state], &description)?;
        }
        Ok(())
    }

    /// `state Name`, `state "Words" as Name`, with `<<choice>>`, `<<fork>>` or `<<join>>`, a
    /// description after a `:`, or a `{` that opens it as a composite.
    fn declare(&mut self, rest: &str, chart: &mut StateChart) -> Result<(), String> {
        let token = |text: &str| text.find(|c: char| c.is_whitespace() || c == '{' || c == '<').unwrap_or(text.len());
        let (id, shown, mut rest) = if let Some(quoted) = rest.strip_prefix('"') {
            let (shown, after) = quoted.split_once('"').ok_or("words in quotes that are never closed")?;
            let after = after.trim_start().strip_prefix("as").ok_or("expected as and a name after the words")?;
            let after = after.trim_start();
            let end = token(after);
            (&after[..end], Some(text::label(shown)), after[end..].trim())
        } else {
            let end = token(rest);
            (&rest[..end], None, rest[end..].trim())
        };
        let (mut opens, mut closes) = (false, false);
        if let Some(before) = rest.strip_suffix("{}") {
            (opens, closes, rest) = (true, true, before.trim_end());
        } else if let Some(before) = rest.strip_suffix('{') {
            (opens, rest) = (true, before.trim_end());
        }
        let mut kind = Kind::Plain;
        if let Some(inner) = rest.strip_prefix("<<") {
            let (word, after) = inner.split_once(">>").ok_or("a << that is never closed with >>")?;
            kind = match word.trim() {
                "choice" => Kind::Choice,
                "fork" => Kind::Fork,
                "join" => Kind::Join,
                other => return Err(format!("<<{}>> is not drawn", text::clip(other))),
            };
            rest = after.trim();
        }
        let description = match rest.strip_prefix(':') {
            Some(words) => Some(text::label(words)),
            None if rest.is_empty() => None,
            None => return Err(format!("did not understand \"{}\"", text::clip(rest))),
        };
        if id == "[*]" {
            return Err("[*] is no state to declare".to_owned());
        }
        let state = self.reference(id, true, chart)?;
        let known = &mut chart.states[state];
        if let Some(shown) = shown.filter(|shown| !shown.is_empty()) {
            known.name = shown;
        }
        if kind != Kind::Plain && known.composite.is_none() {
            known.kind = kind;
        }
        if let Some(description) = description.filter(|words| !words.is_empty()) {
            describe(known, &description)?;
        }
        if opens {
            let opened = self.open(state, chart);
            if closes {
                self.open.pop();
            }
            opened?;
        }
        Ok(())
    }

    /// Opens `state` as a composite: what follows, until its `}`, stands in it.
    fn open(&mut self, state: usize, chart: &mut StateChart) -> Result<(), String> {
        if self.open.len() >= DEEPEST {
            self.open.push(None);
            return Err(format!("composite states nested deeper than {DEEPEST} are drawn in the one around them"));
        }
        if chart.states[state].kind != Kind::Plain {
            self.open.push(None);
            return Err("a choice, a fork or a join holds no states".to_owned());
        }
        if chart.states[state].composite.is_none() {
            if chart.groups.len() >= MOST {
                self.open.push(None);
                return Err("too many composite states".to_owned());
            }
            let parent = chart.states[state].scope;
            chart.groups.push(GroupDef { state: Some(state), parent, direction: None, regions: Vec::new() });
            chart.states[state].composite = Some(chart.groups.len() - 1);
        }
        self.open.push(chart.states[state].composite);
        Ok(())
    }

    /// `--`: what follows in the open composite is a region of its own, running beside those
    /// before. The first `--` makes what was said so far the first region.
    fn region(&mut self, chart: &mut StateChart) -> Result<(), String> {
        let Some(Some(group)) = self.open.last().copied() else {
            return Err("-- parts a composite state into regions, and stands only inside one".to_owned());
        };
        if chart.groups[group].regions.len() >= REGIONS || chart.groups.len() + 2 > MOST {
            return Err("too many regions".to_owned());
        }
        let region = |chart: &mut StateChart| {
            chart.groups.push(GroupDef { state: None, parent: Some(group), direction: None, regions: Vec::new() });
            chart.groups.len() - 1
        };
        if chart.groups[group].regions.is_empty() {
            let first = region(chart);
            for state in &mut chart.states {
                if state.scope == Some(group) {
                    state.scope = Some(first);
                }
            }
            for (index, held) in chart.groups.iter_mut().enumerate() {
                if held.parent == Some(group) && index != first {
                    held.parent = Some(first);
                }
            }
            for kind in [Kind::Start, Kind::End] {
                if let Some(state) = self.ends.remove(&(Some(group), kind)) {
                    self.ends.insert((Some(first), kind), state);
                }
            }
            chart.groups[group].regions.push(first);
        }
        let next = region(chart);
        chart.groups[group].regions.push(next);
        Ok(())
    }

    /// `note left of A : words`, or `note right of A` that starts a block of lines.
    fn note(&mut self, rest: &str, number: usize, chart: &mut StateChart) -> Result<(), String> {
        let (side, rest) = if let Some(rest) = rest.strip_prefix("left of") {
            (Side::Left, rest)
        } else if let Some(rest) = rest.strip_prefix("right of") {
            (Side::Right, rest)
        } else {
            return Err("a note stands left of or right of a state".to_owned());
        };
        let (id, words) = labelled(rest);
        if id == "[*]" {
            return Err("a note stands beside a state, not a start or an end".to_owned());
        }
        let state = self.reference(id, true, chart)?;
        match words {
            Some(words) => text::add_line(note_of(chart, state, side), &text::label(words))?,
            None => self.note = Some(OpenNote { state, side, lines: Vec::new(), line: number }),
        }
        Ok(())
    }

    /// The state that `text` names (`Name`, `Name:::class`), with its classes; `[*]` is the
    /// start of what is open when a transition `leaves` it, and its end when one arrives.
    fn reference(&mut self, text: &str, leaves: bool, chart: &mut StateChart) -> Result<usize, String> {
        let mut parts = text.trim().split(":::");
        let id = parts.next().unwrap_or_default().trim();
        if id.is_empty() || id.contains(char::is_whitespace) || id.contains(['"', '{', '}']) {
            return Err(format!("\"{}\" is no state's name", text::clip(text.trim())));
        }
        let state = if id == "[*]" {
            let scope = self.scope(chart);
            let kind = if leaves { Kind::Start } else { Kind::End };
            if let Some(&state) = self.ends.get(&(scope, kind)) {
                state
            } else {
                let state = add(chart, "[*]", scope, kind)?;
                self.ends.insert((scope, kind), state);
                state
            }
        } else if let Some(&state) = self.named.get(id) {
            state
        } else {
            let state = add(chart, id, self.scope(chart), Kind::Plain)?;
            self.named.insert(id.to_owned(), state);
            state
        };
        chart.states[state].classes.extend(parts.map(str::trim).filter(|class| !class.is_empty()).map(str::to_owned));
        Ok(state)
    }

    /// Everything read: each state gets the styling that was asked for it, in the order Mermaid
    /// lays them over each other (the `default` class, its classes, its own `style`).
    fn finish(self, chart: &mut StateChart) {
        let class = |name: &str| self.classes.get(name).copied().unwrap_or_default();
        for state in &mut chart.states {
            let mut styling = if state.kind == Kind::Plain { class("default") } else { Styling::default() };
            for name in &state.classes {
                styling = styling.with(class(name));
            }
            state.styling = styling;
        }
        for (id, styling) in &self.styles {
            if let Some(&state) = self.named.get(id) {
                chart.states[state].styling = chart.states[state].styling.with(*styling);
            }
        }
    }
}

/// A new state in `scope`.
fn add(chart: &mut StateChart, id: &str, scope: Option<usize>, kind: Kind) -> Result<usize, String> {
    if chart.states.len() >= MOST {
        return Err("too many states".to_owned());
    }
    chart.states.push(StateDef {
        id: id.to_owned(),
        name: if kind == Kind::Plain { text::name(id) } else { String::new() },
        description: String::new(),
        kind,
        scope,
        composite: None,
        classes: Vec::new(),
        styling: Styling::default(),
        notes: [String::new(), String::new()],
    });
    Ok(chart.states.len() - 1)
}

/// Adds a description to `state`. As in Mermaid, the first one a state that shows its bare
/// name is given takes the name's place, and each after it goes under the rule.
fn describe(state: &mut StateDef, words: &str) -> Result<(), String> {
    if state.name == state.id && state.description.is_empty() {
        words.clone_into(&mut state.name);
        return Ok(());
    }
    text::add_line(&mut state.description, words)
}

/// The note on `side` of `state`.
fn note_of(chart: &mut StateChart, state: usize, side: Side) -> &mut String {
    &mut chart.states[state].notes[side as usize]
}

/// What stands before the first `:` that starts no class (`:::`), and the words after it.
fn labelled(text: &str) -> (&str, Option<&str>) {
    let mut from = 0;
    while let Some(found) = text[from..].find(':') {
        let at = from + found;
        if text[at..].starts_with(":::") {
            from = at + 3;
            continue;
        }
        return (text[..at].trim(), Some(text[at + 1..].trim()));
    }
    (text.trim(), None)
}

/// How a state is drawn, worked out once for a layout.
struct Shaped {
    /// The state's own size, without its notes.
    core: (f32, f32),
    /// Its notes.
    aside: Aside,
}

impl Shaped {
    /// The shape of `state`, in a container that flows `way`, met by `lines` transitions.
    fn new(measure: &dyn Measure, state: &StateDef, way: Direction, lines: usize) -> Self {
        let sideways = matches!(way, Direction::Left | Direction::Right);
        let core = match state.kind {
            Kind::Start => (DOT, DOT),
            Kind::End => (RING, RING),
            Kind::Choice => (CHOICE, CHOICE),
            Kind::Fork | Kind::Join => {
                let long = (lines as f32 * BAR_PER_LINE + 24.0).clamp(BAR.0, 400.0).round();
                if sideways { (BAR.1, long) } else { (long, BAR.1) }
            }
            Kind::Plain if state.description.is_empty() => look::boxed(measure, &state.name, Font::LABEL),
            Kind::Plain => {
                let (name, about) = described(measure, state);
                let wide = name.0.max(about.0) + 2.0 * look::PAD.0;
                let tall = 2.0 * look::PAD.1 + name.1 + 2.0 * RULE + about.1;
                (wide.max(look::SMALLEST.0).ceil(), tall.ceil())
            }
        };
        let words = [state.notes[0].as_str(), state.notes[1].as_str()];
        Self { core, aside: Aside::new(measure, words, sideways) }
    }

    /// The state's own box, in the middle of the box `rect` it was given with its notes.
    fn core(&self, rect: Rect) -> Rect {
        let (w, h) = self.core;
        Rect::new((rect.x + (rect.w - w) * 0.5).round(), (rect.y + (rect.h - h) * 0.5).round(), w, h)
    }
}

/// The size of a described state's name and of its description.
fn described(measure: &dyn Measure, state: &StateDef) -> ((f32, f32), (f32, f32)) {
    (
        measure.text(&state.name, Font::STRONG, Some(look::WRAP)),
        measure.text(&state.description, Font::SMALL, Some(look::WRAP)),
    )
}

impl StateDef {
    /// The outline of the state drawn in `rect`: what a line is led on to.
    fn outline(&self, rect: Rect) -> Vec<Point> {
        match self.kind {
            Kind::Start | Kind::End => look::rounded(rect, rect.h * 0.5),
            Kind::Choice => look::diamond(rect),
            Kind::Fork | Kind::Join => look::rounded(rect, 0.0),
            Kind::Plain => look::rounded(rect, look::RADIUS),
        }
    }

    /// Draws the state in `rect`.
    fn draw(&self, scene: &mut Scene, measure: &dyn Measure, rect: Rect) {
        match self.kind {
            Kind::Start => scene.rect(rect, rect.h * 0.5, Role::Solid, Stroke::NONE),
            Kind::End => {
                scene.rect(rect, rect.h * 0.5, Paint::None, Stroke::new(Role::Solid, 1.5));
                let dot = rect.grown(-4.5);
                scene.rect(dot, dot.h * 0.5, Role::Solid, Stroke::NONE);
            }
            Kind::Choice => scene.polygon(look::diamond(rect), Role::Node, look::outline()),
            Kind::Fork | Kind::Join => scene.rect(rect, rect.w.min(rect.h) * 0.5, Role::Solid, Stroke::NONE),
            Kind::Plain => self.draw_plain(scene, measure, rect),
        }
    }

    /// Draws a state that is a box: its name, and under a rule its description.
    fn draw_plain(&self, scene: &mut Scene, measure: &dyn Measure, rect: Rect) {
        let outline = look::outline();
        let stroke = Stroke {
            paint: self.styling.stroke.unwrap_or(outline.paint),
            width: self.styling.width.unwrap_or(outline.width),
            dash: self.styling.dash.unwrap_or(outline.dash),
        };
        let fill = self.styling.fill.unwrap_or(Paint::Role(Role::Node));
        let ink = look::ink_on(fill, self.styling.ink);
        scene.rect(rect, look::RADIUS, fill, stroke);
        if self.description.is_empty() {
            look::words(scene, rect, &self.name, Font::LABEL, ink);
            return;
        }
        let (name, _) = described(measure, self);
        let middle = rect.center().x;
        let top = rect.y + look::PAD.1;
        let wrap = Some(look::WRAP);
        scene.text_at(Point::new(middle, top), (Align::Middle, Align::Start), &self.name, Font::STRONG, ink, wrap);
        let rule = (top + name.1 + RULE).round();
        let line = Stroke { paint: stroke.paint, width: 1.0, dash: Dash::Solid };
        scene.line(vec![Point::new(rect.x, rule), Point::new(rect.right(), rule)], line);
        // The description is quieter than the name, unless the text gave the box a colour.
        let quiet = if matches!(fill, Paint::Rgb(..)) { ink } else { Role::Muted.into() };
        let at = Point::new(middle, rule + RULE);
        scene.text_at(at, (Align::Middle, Align::Start), self.description.as_str(), Font::SMALL, quiet, wrap);
    }
}

impl StateChart {
    /// The way each group flows: its own, or that of the group around it, or the diagram's.
    fn ways(&self) -> Vec<Direction> {
        (0..self.groups.len())
            .map(|group| {
                let mut at = Some(group);
                for _ in 0..=self.groups.len() {
                    let Some(here) = at else { break };
                    if let Some(way) = self.groups[here].direction {
                        return way;
                    }
                    at = self.groups[here].parent;
                }
                self.direction
            })
            .collect()
    }

    /// The groups from `group` out to the outermost.
    fn around(&self, group: Option<usize>) -> Vec<usize> {
        let mut chain = Vec::new();
        let mut at = group;
        while let Some(here) = at.filter(|_| chain.len() <= self.groups.len()) {
            chain.push(here);
            at = self.groups.get(here).and_then(|group| group.parent);
        }
        chain
    }

    /// What the words on a transition stand on: the fill of the innermost composite that holds
    /// the whole of it, or the canvas.
    fn ground(&self, transition: &Transition) -> Paint {
        let lies_in = |state: usize| {
            let def = &self.states[state];
            match def.composite {
                Some(group) => self.groups[group].parent,
                None => def.scope,
            }
        };
        let theirs = self.around(lies_in(transition.to));
        let shared = self.around(lies_in(transition.from)).into_iter().find(|group| theirs.contains(group));
        let composite = self.around(shared).into_iter().find_map(|group| self.groups[group].state);
        match composite {
            Some(state) => self.ground_of(state),
            None => Paint::Role(Role::Canvas),
        }
    }

    /// What stands in a composite state stands on: the colour its text asks for, or its own
    /// among the composites.
    fn ground_of(&self, state: usize) -> Paint {
        match self.states[state].styling.fill {
            Some(fill @ Paint::Rgb(..)) => fill,
            _ => look::group_ground(self.nth(state)),
        }
    }

    /// Which of the composite states `state` is, counted in the order they are told.
    fn nth(&self, state: usize) -> usize {
        self.groups.iter().filter_map(|group| group.state).take_while(|other| *other != state).count()
    }
}

/// A note about a composite state: a group has no side in the layout to stand beside, so the
/// note is a node of its own before it, tied to it.
struct Floating {
    /// Its node in the graph.
    node: usize,
    /// Its words, broken into lines.
    lines: String,
}

impl Chart for StateChart {
    fn layout(&self, measure: &dyn Measure, _: f32) -> Scene {
        let ways = self.ways();
        let way_of = |scope: Option<usize>| scope.and_then(|group| ways.get(group).copied()).unwrap_or(self.direction);
        let mut met = vec![0_usize; self.states.len()];
        for transition in &self.transitions {
            met[transition.from] += 1;
            met[transition.to] += 1;
        }
        let mut nodes = Vec::new();
        let mut ends = Vec::with_capacity(self.states.len());
        let mut looks = Vec::with_capacity(self.states.len());
        for (state, def) in self.states.iter().enumerate() {
            if let Some(group) = def.composite {
                ends.push(End::Group(group));
                looks.push(None);
                continue;
            }
            let shaped = Shaped::new(measure, def, way_of(def.scope), met[state]);
            nodes.push(Node {
                size: shaped.aside.around(shaped.core),
                group: def.scope,
                pointed: matches!(def.kind, Kind::Start | Kind::End | Kind::Choice),
            });
            ends.push(End::Node(nodes.len() - 1));
            looks.push(Some(shaped));
        }
        let plates: Vec<(f32, f32)> = self.transitions.iter().map(|t| look::plate(measure, &t.text)).collect();
        let mut edges: Vec<Edge> = self
            .transitions
            .iter()
            .zip(&plates)
            .map(|(t, plate)| Edge { from: ends[t.from], to: ends[t.to], label: *plate, span: 1 })
            .collect();
        let mut floating = Vec::new();
        for def in &self.states {
            let Some(group) = def.composite else { continue };
            for words in def.notes.iter().filter(|words| !words.is_empty()) {
                let lines = note::wrapped(measure, words, Font::SMALL, note::WRAP);
                nodes.push(Node { size: note::size(measure, &lines), group: def.scope, pointed: false });
                edges.push(Edge {
                    from: End::Node(nodes.len() - 1),
                    to: End::Group(group),
                    label: (0.0, 0.0),
                    span: 1,
                });
                floating.push(Floating { node: nodes.len() - 1, lines });
            }
        }
        let graph = Graph {
            direction: self.direction,
            nodes,
            groups: self
                .groups
                .iter()
                .zip(&ways)
                .map(|(group, way)| Group {
                    parent: group.parent,
                    label: group.state.map_or((0.0, 0.0), |state| look::caption(measure, &self.states[state].name)),
                    direction: Some(*way),
                })
                .collect(),
            edges,
        };
        let placed = graph.place();
        let routes: Vec<Vec<Point>> = placed.edges.iter().map(|route| route.points.clone()).collect();
        let (node_rects, group_rects) = (&placed.nodes, &placed.groups);
        let core_of = |state: usize| match (ends[state], &looks[state]) {
            (End::Node(node), Some(shaped)) => node_rects.get(node).map(|rect| shaped.core(*rect)),
            _ => None,
        };

        let mut scene = Scene::default();
        for (group, rect) in self.groups.iter().zip(group_rects) {
            let Some(state) = group.state else { continue };
            look::group(&mut scene, *rect, self.nth(state));
            let styling = self.states[state].styling;
            if styling.fill.is_some() || styling.stroke.is_some() {
                let stroke = Stroke { paint: styling.stroke.unwrap_or(Paint::Role(Role::Grid)), ..look::guide() };
                scene.rect(*rect, 10.0, styling.fill.unwrap_or(Paint::None), stroke);
            }
        }
        for (group, way) in self.groups.iter().zip(&ways) {
            dividers(&mut scene, &group.regions, group_rects, *way);
        }
        for (transition, route) in self.transitions.iter().zip(&routes) {
            let mut points = route.clone();
            for (state, end) in [(transition.from, false), (transition.to, true)] {
                if let (Some(core), End::Node(node)) = (core_of(state), ends[state]) {
                    look::meet(&mut points, node_rects[node], &self.states[state].outline(core), end);
                }
            }
            scene.arrow(points, look::edge(), (Head::None, Head::Arrow));
        }
        for (note, route) in floating.iter().zip(&routes[self.transitions.len()..]) {
            scene.line(route.clone(), note::tie());
            if let Some(rect) = node_rects.get(note.node) {
                note::draw(&mut scene, *rect, &note.lines);
            }
        }
        let lines: Vec<&[Point]> = routes.iter().map(Vec::as_slice).collect();
        for (group, rect) in self.groups.iter().zip(group_rects) {
            if let Some(state) = group.state {
                look::group_caption(
                    &mut scene,
                    measure,
                    *rect,
                    (&self.states[state].name, self.ground_of(state)),
                    &lines,
                );
            }
        }
        for (state, (def, shaped)) in self.states.iter().zip(&looks).enumerate() {
            let (Some(shaped), Some(core)) = (shaped, core_of(state)) else { continue };
            def.draw(&mut scene, measure, core);
            shaped.aside.draw(&mut scene, core);
        }
        for ((transition, route), plate) in self.transitions.iter().zip(&placed.edges).zip(&plates) {
            if route.points.len() >= 2 {
                look::on_line(&mut scene, route.label, *plate, &transition.text, self.ground(transition));
            }
        }
        scene
    }
}

/// The dashed lines between the regions of a composite state that flows `way`: upright between
/// regions side by side, level between regions over each other.
fn dividers(scene: &mut Scene, regions: &[usize], rects: &[Rect], way: Direction) {
    let mut placed: Vec<Rect> = regions.iter().filter_map(|&region| rects.get(region).copied()).collect();
    if placed.len() < 2 {
        return;
    }
    let stroke = Stroke::new(Role::Grid, 1.0).dashed(Dash::Dashed);
    if matches!(way, Direction::Down | Direction::Up) {
        placed.sort_by(|a, b| a.x.total_cmp(&b.x));
        let top = placed.iter().map(|rect| rect.y).fold(f32::MAX, f32::min);
        let bottom = placed.iter().map(|rect| rect.bottom()).fold(f32::MIN, f32::max);
        for pair in placed.windows(2) {
            let x = f32::midpoint(pair[0].right(), pair[1].x).round();
            scene.line(vec![Point::new(x, top), Point::new(x, bottom)], stroke);
        }
    } else {
        placed.sort_by(|a, b| a.y.total_cmp(&b.y));
        let left = placed.iter().map(|rect| rect.x).fold(f32::MAX, f32::min);
        let right = placed.iter().map(|rect| rect.right()).fold(f32::MIN, f32::max);
        for pair in placed.windows(2) {
            let y = f32::midpoint(pair[0].bottom(), pair[1].y).round();
            scene.line(vec![Point::new(left, y), Point::new(right, y)], stroke);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Item, Roughly};

    fn read_text(text: &str) -> (StateChart, Vec<crate::Problem>) {
        let (_, _, mut source) = crate::read(text).expect("a state diagram");
        let chart = read(&mut source);
        (chart, source.problems)
    }

    fn state<'a>(chart: &'a StateChart, id: &str) -> &'a StateDef {
        chart.states.iter().find(|state| state.id == id).unwrap_or_else(|| panic!("no state {id}"))
    }

    #[test]
    fn a_states_first_description_is_what_it_shows_as_mermaid_does() {
        // One description stands in the box in place of the name; a second goes under the first.
        let (chart, problems) = read_text(
            "stateDiagram-v2\n Idle : Waiting for input\n Busy : Working\n Busy : on a job\n state \"Named\" as N\n N : more\n \
             state Same\n Same : alone\n state Box {\n  inner\n }\n Box : The box",
        );
        assert_eq!(problems, []);
        let shown = |id: &str| (state(&chart, id).name.clone(), state(&chart, id).description.clone());
        assert_eq!(shown("Idle"), ("Waiting for input".to_owned(), String::new()));
        assert_eq!(shown("Busy"), ("Working".to_owned(), "on a job".to_owned()));
        assert_eq!(shown("N"), ("Named".to_owned(), "more".to_owned()));
        assert_eq!(shown("Same"), ("alone".to_owned(), String::new()));
        assert_eq!(shown("Box"), ("The box".to_owned(), String::new()));
    }

    #[test]
    fn states_transitions_and_descriptions_are_read() {
        let (chart, problems) = read_text(
            "stateDiagram-v2\n direction LR\n [*] --> Idle\n Idle --> Busy : start\n Busy-->Idle: done: all of it\n \
             state \"Waiting for the server\" as Waiting\n Busy --> Waiting\n Waiting : polls every second\n \
             Waiting : gives up after a minute\n state Done : finished\n Waiting --> [*]\n Lonely\n hide empty description",
        );
        assert_eq!(problems, []);
        assert_eq!(chart.direction, Direction::Right);
        assert_eq!(state(&chart, "Waiting").name, "Waiting for the server");
        assert_eq!(state(&chart, "Waiting").description, "polls every second\ngives up after a minute");
        assert_eq!((state(&chart, "Done").name.as_str(), state(&chart, "Done").description.as_str()), ("finished", ""));
        let said: Vec<(&str, &str, &str)> = chart
            .transitions
            .iter()
            .map(|t| (chart.states[t.from].id.as_str(), chart.states[t.to].id.as_str(), t.text.as_str()))
            .collect();
        assert_eq!(
            said,
            [
                ("[*]", "Idle", ""),
                ("Idle", "Busy", "start"),
                ("Busy", "Idle", "done: all of it"),
                ("Busy", "Waiting", ""),
                ("Waiting", "[*]", "")
            ]
        );
        let kinds: Vec<Kind> = chart.states.iter().filter(|s| s.id == "[*]").map(|s| s.kind).collect();
        assert_eq!(kinds, [Kind::Start, Kind::End]);
        assert!(chart.states.iter().any(|s| s.id == "Lonely"));
        // A state may be called what only changes how Mermaid draws.
        let (chart, problems) = read_text("stateDiagram-v2\n scale 350 width\n show --> hide\n hide --> show : toggle");
        assert_eq!((problems, chart.states.len(), chart.transitions.len()), (Vec::new(), 2, 2));
    }

    #[test]
    fn composites_have_their_own_start_and_end_and_their_own_regions() {
        let (chart, problems) = read_text(
            "stateDiagram-v2\n [*] --> Active\n state Active {\n  direction LR\n  [*] --> Working\n  Working --> [*]\n  \
             state Deep {\n   [*] --> Down\n  }\n  --\n  [*] --> Watching\n }\n Active --> [*]\n state Empty {}",
        );
        assert_eq!(problems, []);
        let active = state(&chart, "Active").composite.expect("a composite");
        assert_eq!(chart.groups[active].direction, Some(Direction::Right));
        let regions = chart.groups[active].regions.clone();
        assert_eq!(regions.len(), 2);
        // What was said before `--` is the first region, what after it the second.
        assert_eq!(state(&chart, "Working").scope, Some(regions[0]));
        assert_eq!(state(&chart, "Watching").scope, Some(regions[1]));
        let deep = state(&chart, "Deep").composite.expect("nested");
        assert_eq!(chart.groups[deep].parent, Some(regions[0]));
        assert_eq!(state(&chart, "Down").scope, Some(deep));
        // A start for the diagram, for each region of Active and for Deep; an end for the
        // diagram and for the first region.
        let starts = chart.states.iter().filter(|s| s.kind == Kind::Start).count();
        let ends = chart.states.iter().filter(|s| s.kind == Kind::End).count();
        assert_eq!((starts, ends), (4, 2));
        assert!(state(&chart, "Empty").composite.is_some());
        // Laid out: the regions are parted by a dashed line, and the composites are captioned.
        let scene = chart.layout(&Roughly, 800.0);
        let dashed = scene
            .items
            .iter()
            .filter(|item| matches!(item, Item::Line { stroke, .. } if stroke.dash == Dash::Dashed))
            .count();
        assert_eq!(dashed, 1);
        assert!(scene.texts().contains(&"Active") && scene.texts().contains(&"Deep"));
    }

    #[test]
    fn choices_forks_joins_notes_and_styles_are_read() {
        let (chart, problems) = read_text(
            "stateDiagram-v2\n state check <<choice>>\n state split <<fork>>\n state merge <<join>>\n [*] --> check\n \
             check --> split : ok\n check --> [*] : not ok\n split --> A\n split --> B\n A --> merge\n B --> merge\n \
             note right of A : one line\n note left of B\n  first line\n  second line\n end note\n \
             classDef hot fill:#f00,color:white\n class A hot\n B:::hot --> [*]\n style merge stroke:#00f",
        );
        assert_eq!(problems, []);
        assert_eq!(
            [state(&chart, "check").kind, state(&chart, "split").kind, state(&chart, "merge").kind],
            [Kind::Choice, Kind::Fork, Kind::Join]
        );
        assert_eq!(state(&chart, "A").notes, [String::new(), "one line".to_owned()]);
        assert_eq!(state(&chart, "B").notes, ["first line\nsecond line".to_owned(), String::new()]);
        assert_eq!(state(&chart, "A").styling.fill, Some(Paint::Rgb(255, 0, 0)));
        assert_eq!(state(&chart, "B").styling.ink, Some(Paint::Rgb(255, 255, 255)));
        let scene = chart.layout(&Roughly, 800.0);
        assert!(scene.texts().contains(&"one line") && scene.texts().contains(&"first line\nsecond line"));
        assert!(scene.items.iter().any(|item| matches!(item, Item::Rect { fill: Paint::Rgb(255, 0, 0), .. })));
    }

    #[test]
    fn what_makes_no_sense_is_said_and_the_rest_is_drawn() {
        let (chart, problems) = read_text(
            "stateDiagram-v2\n A --> B\n }\n --\n direction sideways\n state x <<history>>\n state \"never closed as y\n \
             two words --> C\n note over A : x\n note right of [*] : x\n [*] : described\n state c <<choice>>\n state c {\n }\n C --> D",
        );
        let lines: Vec<usize> = problems.iter().map(|problem| problem.line).collect();
        assert_eq!(lines, [3, 4, 5, 6, 7, 8, 9, 10, 11, 13], "{problems:?}");
        assert_eq!(chart.transitions.len(), 2);
        assert!(chart.layout(&Roughly, 800.0).items.len() > 6);
        // A note never ended is drawn all the same, and said.
        let (chart, problems) = read_text("stateDiagram-v2\n A --> B\n note left of A\n words");
        assert_eq!(problems.len(), 1);
        assert_eq!(state(&chart, "A").notes[0], "words");
        // Of one longer than there is room for, what there is room for is kept.
        let long = format!("stateDiagram-v2\n note left of A\n{} end note", " some words\n".repeat(400));
        let (chart, problems) = read_text(&long);
        assert_eq!(problems.len(), 1);
        assert!(state(&chart, "A").notes[0].lines().count() > 200);
    }

    #[test]
    fn hostile_text_never_breaks_it() {
        let many = (0..3000).fold(String::new(), |text, n| text + &format!(" s{n} --> s{}\n", n + 1));
        let (large, problems) = read_text(&format!("stateDiagram-v2\n{many}"));
        assert!(large.states.len() <= MOST && !problems.is_empty());
        assert!(large.layout(&Roughly, 800.0).width.is_finite());
        let opens = (0..200).fold(String::new(), |text, n| text + &format!(" state S{n} {{\n"));
        let (deep, problems) = read_text(&format!("stateDiagram-v2\n{opens} A --> B\n{}", " }\n".repeat(200)));
        assert!(deep.groups.len() <= DEEPEST && !problems.is_empty());
        let scene = deep.layout(&Roughly, 800.0);
        assert!(scene.width.is_finite() && scene.height.is_finite());
        let regions = format!("stateDiagram-v2\n state R {{\n{} }}", "  a --> b\n  --\n".repeat(100));
        assert!(read_text(&regions).0.layout(&Roughly, 800.0).width.is_finite());
        for odd in [
            "-->",
            "A -->",
            "--> B",
            "[*] --> [*]",
            "A:::",
            ":::x",
            "state",
            "state \"\" as",
            "note",
            "note left of",
            "é --> ü : ✓",
            "A --> A",
            "state A {\n A --> A\n }",
            "state A {\n note left of A : x\n }",
            "classDef",
            "class",
            "A : ",
        ] {
            let (chart, _) = read_text(&format!("stateDiagram\n {odd}"));
            let scene = chart.layout(&Roughly, 800.0);
            assert!(scene.width.is_finite() && scene.height.is_finite(), "{odd}");
        }
    }

    #[test]
    fn a_state_diagram_is_drawn_with_everything_in_its_place() {
        let diagram = crate::parse(
            "stateDiagram-v2\n [*] --> Idle\n Idle --> Loading : fetch\n Loading --> Ready\n Loading --> Failed : error\n \
             Failed --> Idle : retry\n Ready --> [*]\n note right of Loading : shows a spinner\n Ready : the data is shown",
        )
        .expect("a diagram");
        assert_eq!(diagram.problems, []);
        let scene = diagram.layout(&Roughly, 800.0);
        let all = Rect::new(0.0, 0.0, scene.width, scene.height);
        assert!(all.holds(scene.bounds(&Roughly).expect("something drawn"), 0.01));
        // No two boxes (states and notes) overlap, and all stand on the same grid of whole pixels.
        let boxes: Vec<Rect> = scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Rect { rect, fill: Paint::Role(Role::Node | Role::Group), .. } => Some(*rect),
                _ => None,
            })
            .collect();
        assert!(boxes.len() >= 5, "{boxes:?}");
        for (index, one) in boxes.iter().enumerate() {
            assert!((one.x - boxes[0].x).fract() == 0.0 && (one.y - boxes[0].y).fract() == 0.0, "{one:?}");
            for other in &boxes[index + 1..] {
                assert!(!one.overlaps(*other), "{one:?} {other:?}");
            }
        }
        for words in ["Idle", "Loading", "fetch", "retry", "shows a spinner", "the data is shown"] {
            assert!(scene.texts().contains(&words), "{words}");
        }
    }

    #[test]
    fn words_are_wrapped_flush_left_at_blanks() {
        let lines = note::wrapped(&Roughly, "one two three four five six seven eight", Font::SMALL, 60.0);
        assert!(lines.lines().count() > 2, "{lines}");
        assert!(lines.lines().all(|line| Roughly.text(line, Font::SMALL, None).0 <= 60.0 || !line.contains(' ')));
        assert_eq!(note::wrapped(&Roughly, "a\nb", Font::SMALL, 60.0), "a\nb");
        assert_eq!(note::wrapped(&Roughly, "", Font::SMALL, 60.0), "");
    }
}
