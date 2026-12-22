//! Flowcharts (`flowchart TD`, `graph LR`): nodes in many shapes, joined by lines that may
//! carry words, gathered in subgraphs, each styled if the text asks.
//!
//! What is read: a node's shape from the brackets around its words (`[box]`, `(round)`,
//! `([pill])`, `[[subroutine]]`, `[(database)]`, `((circle))`, `(((double)))`, `{decision}`,
//! `{{hexagon}}`, `[/leaning/]`, `[\leaning\]`, `[/trapezoid\]`, `[\trapezoid/]`, `>flag]`, and
//! `@{ shape: …, label: … }`); lines solid, thick (`==>`), dotted (`-.->`) or unseen (`~~~`),
//! longer with more dashes, ending in an arrow, a dot (`--o`), a cross (`--x`) or nothing
//! (`---`), at one end or both, with words between pipes or inside the line, and a name of its
//! own (`A e1@--> B`, whose `e1@{ … }` and `class e1 …` only animate it and are passed over);
//! chains and `&`; a Markdown string (`` "`…`" ``) over several lines;
//! `subgraph … end` with a `direction` of its own; `classDef`, `class`, `:::`, `style` and
//! `linkStyle`. A `click` is passed over: a diagram here starts nothing.

use std::collections::HashMap;

use crate::graph::{Direction, Edge, End, Graph, Group, Node};
use crate::look;
use crate::scene::{Dash, Font, Head, Measure, Paint, Point, Rect, Role, Scene, Stroke};
use crate::text::{self, Styling};
use crate::{Chart, Source};

/// The most nodes and lines drawn: a larger chart is cut off, and says so.
const MOST: usize = 600;

/// How tall the lid of a database is, from its rim to its top.
const LID: f32 = 7.0;

/// The outline a node is drawn with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Box,
    Round,
    Pill,
    Subroutine,
    Database,
    Circle,
    Double,
    Decision,
    Hexagon,
    /// Leaning to the right (`true`) or to the left.
    Leaning(bool),
    /// Narrow at the top (`true`) or at the bottom.
    Trapezoid(bool),
    Flag,
}

#[derive(Debug, Clone, PartialEq)]
struct NodeDef {
    id: String,
    text: String,
    shape: Shape,
    group: Option<usize>,
    styling: Styling,
    classes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct GroupDef {
    id: String,
    title: String,
    parent: Option<usize>,
    direction: Option<Direction>,
    styling: Styling,
}

/// How a line is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Weight {
    Normal,
    Thick,
    Dotted,
    Unseen,
}

#[derive(Debug, Clone, PartialEq)]
struct EdgeDef {
    from: usize,
    to: usize,
    text: String,
    weight: Weight,
    heads: (Head, Head),
    span: u32,
    styling: Styling,
}

/// A flowchart, read.
#[derive(Debug, Default)]
struct Flowchart {
    direction: Direction,
    nodes: Vec<NodeDef>,
    groups: Vec<GroupDef>,
    edges: Vec<EdgeDef>,
}

/// Reads a flowchart.
pub(crate) fn parse(source: &mut Source) -> Box<dyn Chart> {
    Box::new(read(source))
}

/// Reads a flowchart's lines.
fn read(source: &mut Source) -> Flowchart {
    let mut chart = Flowchart::default();
    let mut reader = Reader::default();
    // The way it flows, and what may follow it on that line: `graph LR; A --> B`.
    let mut header = statements(source.header).into_iter();
    chart.direction = header.next().and_then(Direction::named).unwrap_or_default();
    for statement in header {
        if let Err(problem) = reader.statement(statement, &mut chart) {
            source.problem(source.number, problem);
        }
    }
    let lines = std::mem::take(&mut source.lines);
    for (line, said) in text::unbroken(&lines) {
        for statement in statements(&said) {
            if let Err(problem) = reader.statement(statement, &mut chart) {
                source.problem(line.number, problem);
            }
        }
    }
    if chart.nodes.len() >= MOST || chart.edges.len() >= MOST {
        source.problem(
            lines.last().map_or(1, |line| line.number),
            format!("only the first {MOST} nodes and lines are drawn"),
        );
    }
    reader.finish(&mut chart);
    chart
}

/// A line's statements: it may hold several, parted by `;` (outside quotes, and not the one that closes a
/// character's code).
fn statements(line: &str) -> Vec<&str> {
    // In these a `#` begins a colour.
    let styles = |said: &str| ["style", "classDef", "linkStyle"].iter().any(|word| said.starts_with(word));
    let (mut parts, mut start, mut quoted) = (Vec::new(), 0, false);
    for (at, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => {
                let said = line[start..at].trim();
                if text::in_code(said) && !styles(said) {
                    continue;
                }
                parts.push(said);
                start = at + 1;
            }
            _ => {}
        }
    }
    parts.push(line[start..].trim());
    parts.retain(|part| !part.is_empty());
    parts
}

/// What is known while a flowchart is read.
#[derive(Default)]
struct Reader {
    /// Each node's place in the chart, by its name.
    named: HashMap<String, usize>,
    /// The subgraphs that are open, the innermost last: for one too many, the one around it (`None`: none).
    open: Vec<Option<usize>>,
    /// What each `classDef` asks for.
    classes: HashMap<String, Styling>,
    /// The classes subgraphs were given, by their names.
    grouped: Vec<(String, String)>,
    /// What `style` asks for, by a node's or a subgraph's name: laid over its classes.
    styles: Vec<(String, Styling)>,
    /// What `linkStyle` asks for: for one line by its number, or for all (`None`).
    links: Vec<(Option<usize>, Styling)>,
    /// The names lines were given (`A e1@--> B`): a name of these is no node.
    lines: std::collections::HashSet<String>,
}

impl Reader {
    fn statement(&mut self, statement: &str, chart: &mut Flowchart) -> Result<(), String> {
        let (word, rest) = statement.split_once(char::is_whitespace).unwrap_or((statement, ""));
        let rest = rest.trim();
        match word {
            "subgraph" => {
                let (id, title) = match rest.split_once('[') {
                    Some((id, title)) if rest.ends_with(']') => (id.trim(), text::label(&title[..title.len() - 1])),
                    _ => (rest, text::label(rest)),
                };
                let id = if id.is_empty() { format!("subgraph {}", chart.groups.len()) } else { text::label(id) };
                let parent = self.group();
                if chart.groups.len() >= MOST {
                    self.open.push(parent);
                    return Err("too many subgraphs".to_owned());
                }
                chart.groups.push(GroupDef { id, title, parent, direction: None, styling: Styling::default() });
                self.open.push(Some(chart.groups.len() - 1));
            }
            "end" if rest.is_empty() => {
                self.open.pop().ok_or("an end without a subgraph")?;
            }
            "direction" => {
                let way = Direction::named(rest).ok_or_else(|| format!("{rest} is no direction"))?;
                match self.group() {
                    Some(group) => chart.groups[group].direction = Some(way),
                    None => chart.direction = way,
                }
            }
            "classDef" => {
                let (names, properties) =
                    rest.split_once(char::is_whitespace).ok_or("a classDef needs a name and what it sets")?;
                for name in names.split(',') {
                    self.classes.insert(name.trim().to_owned(), Styling::read(properties));
                }
            }
            "class" => {
                let (ids, class) = rest.rsplit_once(char::is_whitespace).ok_or("class needs nodes and a class")?;
                // A class for a named line only animates it: nothing here moves.
                for id in ids.split(',').map(str::trim) {
                    if self.lines.contains(id) {
                        continue;
                    }
                    if chart.groups.iter().any(|group| group.id == id) {
                        self.grouped.push((id.to_owned(), class.trim().to_owned()));
                        continue;
                    }
                    let node = self.node(id, chart)?;
                    chart.nodes[node].classes.push(class.trim().to_owned());
                }
            }
            "style" => {
                let (ids, properties) =
                    rest.split_once(char::is_whitespace).ok_or("style needs a node and what it sets")?;
                for id in ids.split(',') {
                    self.styles.push((id.trim().to_owned(), Styling::read(properties)));
                }
            }
            "linkStyle" => {
                let (which, properties) =
                    rest.split_once(char::is_whitespace).ok_or("linkStyle needs a line and what it sets")?;
                let styling = Styling::read(properties);
                for number in which.split(',') {
                    match number.trim() {
                        "default" => self.links.push((None, styling)),
                        number => self.links.push((
                            Some(number.parse().map_err(|_| format!("{number} is no line's number"))?),
                            styling,
                        )),
                    }
                }
            }
            // What a browser would act on: nothing here does.
            "click" | "interpolate" | "href" | "call" if !rest.starts_with(['-', '=', '~', '<', '&']) => {}
            // `e1@{ animate: true }`, `e1@{ curve: linear }`: how a named line moves or bends,
            // which a still, routed drawing has no use for.
            _ if statement.split_once("@{").is_some_and(|(id, _)| self.lines.contains(id.trim())) => {}
            _ => self.chain(statement, chart)?,
        }
        Ok(())
    }

    /// The subgraph that is open, if one is.
    fn group(&self) -> Option<usize> {
        self.open.last().copied().flatten()
    }

    /// `A --> B & C -->|words| D`: nodes, and lines from each of one set to each of the next.
    ///
    /// All of it is read before any of it is kept: a statement that makes no sense leaves nothing behind.
    fn chain(&mut self, statement: &str, chart: &mut Flowchart) -> Result<(), String> {
        let mut cursor = Cursor { text: statement, at: 0, nodes: 0 };
        let mut sets = vec![cursor.set()?];
        let mut links = Vec::new();
        while let Some(link) = cursor.link()? {
            links.push(link);
            sets.push(cursor.set()?);
        }
        cursor.skip();
        if !cursor.rest().is_empty() {
            return Err(format!("did not understand \"{}\"", text::clip(cursor.rest())));
        }
        let mut sets = sets.into_iter();
        let mut from = self.keep(sets.next().unwrap_or_default(), chart)?;
        for (link, set) in links.into_iter().zip(sets) {
            if let Some(name) = link.name {
                self.lines.insert(name.to_owned());
            }
            let to = self.keep(set, chart)?;
            // Each to each, as far as there is room: no further pair is even looked at.
            let room = MOST.saturating_sub(chart.edges.len());
            let pairs = from.iter().flat_map(|&from| to.iter().map(move |&to| (from, to))).take(room);
            chart.edges.extend(pairs.map(|(from, to)| EdgeDef {
                from,
                to,
                text: link.text.clone(),
                weight: link.weight,
                heads: link.heads,
                span: link.span,
                styling: Styling::default(),
            }));
            from = to;
        }
        Ok(())
    }

    /// The nodes a set of a chain names, each as it was said there.
    fn keep(&mut self, set: Vec<Said>, chart: &mut Flowchart) -> Result<Vec<usize>, String> {
        let mut nodes = Vec::with_capacity(set.len());
        for said in set {
            let node = self.node(said.id, chart)?;
            let known = &mut chart.nodes[node];
            if let Some(text) = said.text {
                known.text = text;
            }
            known.shape = said.shape.unwrap_or(known.shape);
            known.classes.extend(said.classes);
            nodes.push(node);
        }
        Ok(nodes)
    }

    /// The node called `id`: the one there is, or a new one in the subgraph that is open.
    fn node(&mut self, id: &str, chart: &mut Flowchart) -> Result<usize, String> {
        if id.is_empty() {
            return Err("a node needs a name".to_owned());
        }
        if let Some(&node) = self.named.get(id) {
            // First said outside a subgraph, then inside one: it is in that subgraph.
            if chart.nodes[node].group.is_none() {
                chart.nodes[node].group = self.group();
            }
            return Ok(node);
        }
        if chart.nodes.len() >= MOST {
            return Err("too many nodes".to_owned());
        }
        chart.nodes.push(NodeDef {
            id: id.to_owned(),
            text: text::name(id),
            shape: Shape::Box,
            group: self.group(),
            styling: Styling::default(),
            classes: Vec::new(),
        });
        self.named.insert(id.to_owned(), chart.nodes.len() - 1);
        Ok(chart.nodes.len() - 1)
    }

    /// Everything read: each node and line gets the styling that was asked for it, in the order
    /// Mermaid lays them over each other (the `default` class, its classes, its own `style`).
    fn finish(self, chart: &mut Flowchart) {
        let class = |name: &str| self.classes.get(name).copied().unwrap_or_default();
        for node in &mut chart.nodes {
            let mut styling = class("default");
            for name in &node.classes {
                styling = styling.with(class(name));
            }
            node.styling = styling;
        }
        for (id, name) in &self.grouped {
            for group in chart.groups.iter_mut().filter(|group| group.id == *id) {
                group.styling = group.styling.with(class(name));
            }
        }
        for (id, styling) in &self.styles {
            if let Some(&node) = self.named.get(id) {
                chart.nodes[node].styling = chart.nodes[node].styling.with(*styling);
            }
            for group in chart.groups.iter_mut().filter(|group| group.id == *id) {
                group.styling = group.styling.with(*styling);
            }
        }
        for (which, styling) in &self.links {
            match which {
                None => chart.edges.iter_mut().for_each(|edge| edge.styling = styling.with(edge.styling)),
                Some(number) => {
                    if let Some(edge) = chart.edges.get_mut(*number) {
                        edge.styling = edge.styling.with(*styling);
                    }
                }
            }
        }
    }
}

/// A node as one place in a statement says it.
struct Said<'a> {
    id: &'a str,
    /// Its words and its shape, where they are said here.
    text: Option<String>,
    shape: Option<Shape>,
    classes: Vec<String>,
}

/// A line as a statement says it.
struct Link<'a> {
    /// The name it was given (`e1` of `A e1@--> B`), if any.
    name: Option<&'a str>,
    text: String,
    weight: Weight,
    heads: (Head, Head),
    span: u32,
}

/// The brackets that open a node's words, what closes them and the shape they stand for: the
/// longest first, as `((` is no `(`.
const BRACKETS: [(&str, &str, Shape); 14] = [
    ("(((", ")))", Shape::Double),
    ("((", "))", Shape::Circle),
    ("([", "])", Shape::Pill),
    ("[[", "]]", Shape::Subroutine),
    ("[(", ")]", Shape::Database),
    ("[/", "/]", Shape::Leaning(true)),
    ("[/", "\\]", Shape::Trapezoid(true)),
    ("[\\", "\\]", Shape::Leaning(false)),
    ("[\\", "/]", Shape::Trapezoid(false)),
    ("{{", "}}", Shape::Hexagon),
    ("(", ")", Shape::Round),
    ("[", "]", Shape::Box),
    ("{", "}", Shape::Decision),
    (">", "]", Shape::Flag),
];

/// A place in a statement.
struct Cursor<'a> {
    text: &'a str,
    at: usize,
    /// How many nodes were read.
    nodes: usize,
}

/// Where the search for what closes `text` begins: after the words, if they are quoted, which may hold it.
fn past_quotes(text: &str) -> usize {
    let words = text.trim_start();
    let end = words.strip_prefix('"').and_then(|words| words.find('"'));
    end.map_or(0, |end| text.len() - words.len() + end + 2)
}

impl<'a> Cursor<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn skip(&mut self) {
        self.at += self.rest().len() - self.rest().trim_start().len();
    }

    /// Steps over `word` if it stands here.
    fn take(&mut self, word: &str) -> bool {
        let there = self.rest().starts_with(word);
        if there {
            self.at += word.len();
        }
        there
    }

    /// `A & B[Text] & C`: one node or several. What follows as many as are drawn is not looked at.
    fn set(&mut self) -> Result<Vec<Said<'a>>, String> {
        let mut nodes = Vec::new();
        loop {
            nodes.push(self.node()?);
            self.nodes += 1;
            if self.nodes >= MOST {
                self.at = self.text.len();
            }
            self.skip();
            if !self.take("&") {
                return Ok(nodes);
            }
        }
    }

    /// A node: its name, then perhaps its words in brackets, then perhaps `:::class`.
    fn node(&mut self) -> Result<Said<'a>, String> {
        self.skip();
        let rest = self.rest();
        let named = |c: char| c.is_alphanumeric() || c == '_';
        let mut end = 0;
        let mut chars = rest.char_indices().peekable();
        while let Some((at, c)) = chars.next() {
            // A dash or a dot belongs to a name only between two of its characters: `a-b`, not `a-->`.
            let inside = matches!(c, '-' | '.') && at > 0 && chars.peek().is_some_and(|&(_, next)| named(next));
            if !(named(c) || inside) {
                break;
            }
            end = at + c.len_utf8();
        }
        let id = &rest[..end];
        if id.is_empty() {
            return Err(format!("expected a node at \"{}\"", text::clip(rest)));
        }
        self.at += end;
        let mut said = Said { id, text: None, shape: None, classes: Vec::new() };
        if self.take("@{") {
            let inner = self.until("}")?;
            (said.text, said.shape) = attributes(inner);
        } else {
            let rest = self.rest();
            let closed =
                BRACKETS.iter().filter(|(open, ..)| rest.starts_with(open)).filter_map(|&(open, close, shape)| {
                    let inner = &rest[open.len()..];
                    let from = past_quotes(inner);
                    let end = inner.get(from..)?.find(close)? + from;
                    Some((open.len() + end + close.len(), text::label(&inner[..end]), shape, open.len()))
                });
            // The longest opening that is closed, and of two that open alike (`[/a/]`, `[/a\]`)
            // the one that closes first.
            let found = closed
                .min_by_key(|&(used, _, _, open)| (std::cmp::Reverse(open), used))
                .map(|(used, words, shape, _)| (used, words, shape));
            if let Some((used, words, shape)) = found {
                self.at += used;
                (said.text, said.shape) = (Some(words), Some(shape));
            } else if BRACKETS.iter().any(|(open, ..)| rest.starts_with(open) && *open != ">") {
                return Err(format!("the words of {id} are never closed"));
            }
        }
        while self.take(":::") {
            let rest = self.rest();
            let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-')).unwrap_or(rest.len());
            said.classes.push(rest[..end].to_owned());
            self.at += end;
        }
        Ok(said)
    }

    /// What stands before `close`, stepping over both.
    fn until(&mut self, close: &str) -> Result<&'a str, String> {
        let rest = self.rest();
        let end = rest.find(close).ok_or_else(|| format!("expected {close}"))?;
        self.at += end + close.len();
        Ok(&rest[..end])
    }

    /// A line to the next node, if one stands here: `-->`, `---`, `-.->`, `==>`, `~~~`, each
    /// longer with more of its strokes, with `o`, `x` or `<` before it and `>`, `o` or `x` after,
    /// and its words either inside it (`-- words -->`) or between pipes after it.
    fn link(&mut self) -> Result<Option<Link<'a>>, String> {
        self.skip();
        // `A e1@--> B`: the line's own name stands before it.
        let rest = self.rest();
        let named = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
        let name = (named > 0 && rest[named..].starts_with('@') && !rest[named..].starts_with("@{")).then(|| {
            self.at += named + 1;
            &rest[..named]
        });
        let rest = self.rest();
        let bytes = rest.as_bytes();
        let stroke = |b: u8| matches!(b, b'-' | b'=' | b'.' | b'~');
        let mut at = 0;
        let mut start = Head::None;
        if let (Some(&mark), Some(&next)) = (bytes.first(), bytes.get(1))
            && matches!(mark, b'<' | b'o' | b'x')
            && matches!(next, b'-' | b'=')
        {
            start = head(mark);
            at = 1;
        }
        if !bytes.get(at).copied().is_some_and(stroke) {
            return if (rest.is_empty() || at == 0) && name.is_none() {
                Ok(None)
            } else {
                Err(format!("did not understand \"{}\"", text::clip(rest)))
            };
        }
        let run = |from: usize| bytes[from..].iter().take_while(|&&b| stroke(b)).count();
        let mut strokes = &rest[at..at + run(at)];
        at += strokes.len();
        let mut words = String::new();
        // `-- words -->`, `== words ==>`, `-. words .->`: the line goes on after its words.
        let opens = matches!(strokes, "--" | "==") || (strokes.starts_with('-') && strokes.ends_with('.'));
        // An `o` or an `x` ends a line only where no word goes on after it.
        let ended = |at: usize| match bytes.get(at) {
            Some(b'>') => true,
            Some(b'o' | b'x') => bytes.get(at + 1).is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'_'),
            _ => false,
        };
        if opens && !ended(at) {
            let closing = match strokes.as_bytes()[strokes.len() - 1] {
                b'=' => "==",
                b'.' => ".-",
                _ => "--",
            };
            let from = past_quotes(&rest[at..]);
            let found = rest.get(at + from..).and_then(|after| after.find(closing));
            let found = from + found.ok_or_else(|| format!("the line at \"{}\" never ends", text::clip(rest)))?;
            words = text::label(&rest[at..at + found]);
            at += found;
            strokes = &rest[at..at + run(at)];
            at += strokes.len();
        }
        let mut end = Head::None;
        if ended(at) {
            end = head(bytes[at]);
            at += 1;
        }
        let count = |stroke: char| strokes.chars().filter(|c| *c == stroke).count() as u32;
        let (weight, span) = if strokes.contains('~') {
            (Weight::Unseen, count('~').saturating_sub(2))
        } else if strokes.contains('.') {
            (Weight::Dotted, count('.'))
        } else if strokes.contains('=') {
            (Weight::Thick, count('=').saturating_sub(if end == Head::None { 2 } else { 1 }))
        } else {
            (Weight::Normal, count('-').saturating_sub(if end == Head::None { 2 } else { 1 }))
        };
        self.at += at;
        self.skip();
        if self.take("|") {
            let rest = self.rest();
            let from = past_quotes(rest);
            let close = rest.get(from..).and_then(|after| after.find('|')).ok_or("expected |")? + from;
            words = text::label(&rest[..close]);
            self.at += close + 1;
        }
        Ok(Some(Link { name, text: words, weight, heads: (start, end), span: span.max(1) }))
    }
}

/// What a mark at the end of a line stands for.
fn head(mark: u8) -> Head {
    match mark {
        b'o' => Head::Dot,
        b'x' => Head::Cross,
        _ => Head::Arrow,
    }
}

/// What `@{ shape: diamond, label: "Words" }` says of a node: its words, and its shape (a box for one that is
/// not known).
fn attributes(inner: &str) -> (Option<String>, Option<Shape>) {
    let (mut words, mut shape) = (None, None);
    let mut rest = inner;
    while let Some((key, after)) = rest.split_once(':') {
        let after = after.trim_start();
        // A value in quotes may hold a comma.
        let (value, next) = match after.strip_prefix('"').and_then(|quoted| quoted.split_once('"')) {
            Some((value, next)) => (value, next.trim_start().trim_start_matches(',')),
            None => after.split_once(',').unwrap_or((after, "")),
        };
        match key.trim() {
            "label" => words = Some(text::label(value)),
            "shape" => {
                shape = Some(match value.trim() {
                    "rounded" | "event" => Shape::Round,
                    "stadium" | "pill" | "terminal" => Shape::Pill,
                    "subproc" | "subprocess" | "subroutine" | "fr-rect" | "framed-rectangle" => Shape::Subroutine,
                    "cyl" | "cylinder" | "database" | "db" | "lin-cyl" | "lined-cylinder" | "disk" => Shape::Database,
                    "circle" | "circ" | "sm-circ" | "small-circle" | "start" | "f-circ" | "filled-circle"
                    | "junction" | "cross-circ" | "crossed-circle" | "summary" => Shape::Circle,
                    "dbl-circ" | "double-circle" | "fr-circ" | "framed-circle" | "stop" => Shape::Double,
                    "diam" | "diamond" | "decision" | "question" => Shape::Decision,
                    "hex" | "hexagon" | "prepare" => Shape::Hexagon,
                    "lean-r" | "lean-right" | "in-out" => Shape::Leaning(true),
                    "lean-l" | "lean-left" | "out-in" => Shape::Leaning(false),
                    "trap-b" | "trapezoid" | "trapezoid-bottom" | "priority" => Shape::Trapezoid(true),
                    "trap-t" | "inv-trapezoid" | "trapezoid-top" | "manual" => Shape::Trapezoid(false),
                    // Mermaid's `flag` is a paper tape, a box with wavy edges: no `odd` one.
                    "odd" => Shape::Flag,
                    _ => Shape::Box,
                });
            }
            _ => {}
        }
        rest = next;
    }
    (words, shape)
}

impl Shape {
    /// How large a node of this shape is around its words.
    fn size(self, measure: &dyn Measure, words: &str) -> (f32, f32) {
        let (w, h) = look::boxed(measure, words, Font::LABEL);
        match self {
            Self::Box | Self::Round => (w, h),
            Self::Pill => (w + h * 0.3, h),
            Self::Subroutine => (w + 16.0, h),
            Self::Database => (w, h + 16.0),
            Self::Circle | Self::Double => {
                let across = (w - look::PAD.0).max(h) + if self == Self::Double { 12.0 } else { 2.0 };
                (across, across)
            }
            Self::Decision => (w + 40.0, h + 26.0),
            Self::Hexagon | Self::Leaning(_) | Self::Trapezoid(_) => (w + 26.0, h),
            Self::Flag => (w + 14.0, h),
        }
    }

    /// The corners of the shape in `rect`, where its outline is not simply that box: what it is
    /// drawn from, and what a line that arrives at the box is led on to.
    fn outline(self, rect: Rect) -> Option<Vec<Point>> {
        let (left, right, top, bottom) = (rect.x, rect.right(), rect.y, rect.bottom());
        let center = rect.center();
        let lean = 13.0_f32.min(rect.w * 0.25);
        let corners = |points: &[(f32, f32)]| Some(points.iter().map(|&(x, y)| Point::new(x, y)).collect());
        match self {
            Self::Box | Self::Round | Self::Subroutine => None,
            Self::Pill | Self::Circle | Self::Double => Some(look::rounded(rect, rect.h * 0.5)),
            Self::Database => {
                // The upper half of its lid, then the lower half of its floor.
                let lid = Rect::new(left, top, rect.w, 2.0 * LID);
                let mut points: Vec<Point> =
                    look::ellipse(lid).into_iter().filter(|point| point.y <= lid.center().y + 0.01).collect();
                points.sort_by(|a, b| a.x.total_cmp(&b.x));
                let floor: Vec<Point> =
                    points.iter().rev().map(|point| Point::new(point.x, top + bottom - point.y)).collect();
                points.extend(floor);
                Some(points)
            }
            Self::Decision => corners(&[(center.x, top), (right, center.y), (center.x, bottom), (left, center.y)]),
            Self::Hexagon => corners(&[
                (left + lean, top),
                (right - lean, top),
                (right, center.y),
                (right - lean, bottom),
                (left + lean, bottom),
                (left, center.y),
            ]),
            Self::Leaning(to_right) => {
                let (upper, lower) = if to_right { (lean, 0.0) } else { (0.0, lean) };
                corners(&[(left + upper, top), (right - lower, top), (right - upper, bottom), (left + lower, bottom)])
            }
            Self::Trapezoid(narrow_top) => {
                let (upper, lower) = if narrow_top { (lean, 0.0) } else { (0.0, lean) };
                corners(&[(left + upper, top), (right - upper, top), (right - lower, bottom), (left + lower, bottom)])
            }
            Self::Flag => {
                corners(&[(left, top), (right, top), (right, bottom), (left, bottom), (left + lean, center.y)])
            }
        }
    }

    /// Draws the shape in `rect`.
    fn draw(self, scene: &mut Scene, rect: Rect, fill: Paint, stroke: Stroke) {
        let (left, right, top, bottom) = (rect.x, rect.right(), rect.y, rect.bottom());
        let center = rect.center();
        let lean = 13.0_f32.min(rect.w * 0.25);
        match self {
            Self::Box => scene.rect(rect, look::RADIUS, fill, stroke),
            Self::Round => scene.rect(rect, 14.0, fill, stroke),
            Self::Pill | Self::Circle => scene.rect(rect, rect.h * 0.5, fill, stroke),
            Self::Double => {
                scene.rect(rect, rect.h * 0.5, fill, stroke);
                scene.rect(rect.grown(-4.0), rect.h * 0.5, Paint::None, stroke);
            }
            Self::Subroutine => {
                scene.rect(rect, 3.0, fill, stroke);
                for x in [left + 8.0, right - 8.0] {
                    scene.line(vec![Point::new(x, top + 1.0), Point::new(x, bottom - 1.0)], stroke);
                }
            }
            Self::Database => {
                // A can: its side, its floor and its lid, the lid drawn last so that it lies on top.
                let lid = LID;
                let (cap, floor) =
                    (Rect::new(left, top, rect.w, 2.0 * lid), Rect::new(left, bottom - 2.0 * lid, rect.w, 2.0 * lid));
                scene.polygon(look::ellipse(floor), fill, stroke);
                scene.rect(Rect::new(left, top + lid, rect.w, rect.h - 2.0 * lid), 0.0, fill, Stroke::NONE);
                for x in [left, right] {
                    scene.line(vec![Point::new(x, top + lid), Point::new(x, bottom - lid)], stroke);
                }
                scene.polygon(look::ellipse(cap), fill, stroke);
            }
            Self::Decision | Self::Hexagon | Self::Leaning(_) | Self::Trapezoid(_) => {
                scene.polygon(self.outline(rect).unwrap_or_default(), fill, stroke);
            }
            Self::Flag => {
                // Notched at its left: two halves that are each convex, under one outline.
                let notch = Point::new(left + lean, center.y);
                let (a, b, c, d) = (
                    Point::new(left, top),
                    Point::new(right, top),
                    Point::new(right, bottom),
                    Point::new(left, bottom),
                );
                let half = Point::new(right, center.y);
                scene.polygon(vec![a, b, half, notch], fill, Stroke::NONE);
                scene.polygon(vec![notch, half, c, d], fill, Stroke::NONE);
                scene.line(vec![a, b, c, d, notch, a], stroke);
            }
        }
    }
}

impl Chart for Flowchart {
    fn layout(&self, measure: &dyn Measure, _: f32) -> Scene {
        // A name that is a subgraph's stands for the subgraph: a line to it ends at its frame.
        let group_named = |id: &str| self.groups.iter().position(|group| group.id == id);
        let stands_for: Vec<Option<usize>> = self.nodes.iter().map(|node| group_named(&node.id)).collect();
        let sizes: Vec<(f32, f32)> = self.nodes.iter().map(|node| node.shape.size(measure, &node.text)).collect();
        let plates: Vec<(f32, f32)> = self.edges.iter().map(|edge| look::plate(measure, &edge.text)).collect();
        let end = |node: usize| stands_for[node].map_or(End::Node(node), End::Group);
        let graph = Graph {
            direction: self.direction,
            // A node that only stands for a subgraph takes no room.
            nodes: (0..self.nodes.len())
                .map(|node| Node {
                    size: if stands_for[node].is_some() { (0.0, 0.0) } else { sizes[node] },
                    group: self.nodes[node].group,
                    pointed: matches!(self.nodes[node].shape, Shape::Decision | Shape::Circle | Shape::Double),
                })
                .collect(),
            groups: self
                .groups
                .iter()
                .map(|group| Group {
                    parent: group.parent,
                    label: look::caption(measure, &group.title),
                    direction: group.direction,
                })
                .collect(),
            edges: self
                .edges
                .iter()
                .zip(&plates)
                .map(|(edge, plate)| Edge { from: end(edge.from), to: end(edge.to), label: *plate, span: edge.span })
                .collect(),
        };
        let placed = graph.place();
        let mut scene = Scene::default();
        for (nth, (group, rect)) in self.groups.iter().zip(&placed.groups).enumerate() {
            look::group(&mut scene, *rect, nth);
            if group.styling.fill.is_some() || group.styling.stroke.is_some() {
                let stroke = Stroke { paint: group.styling.stroke.unwrap_or(Paint::Role(Role::Grid)), ..look::guide() };
                scene.rect(*rect, 10.0, group.styling.fill.unwrap_or(Paint::None), stroke);
            }
        }
        for (edge, route) in self.edges.iter().zip(&placed.edges) {
            let base = match edge.weight {
                Weight::Unseen => continue,
                Weight::Normal => look::edge(),
                Weight::Thick => Stroke { width: 2.5, ..look::edge() },
                Weight::Dotted => look::edge().dashed(Dash::Dashed),
            };
            let stroke = Stroke {
                paint: edge.styling.stroke.unwrap_or(base.paint),
                width: edge.styling.width.unwrap_or(base.width),
                dash: edge.styling.dash.unwrap_or(base.dash),
            };
            // Each end is led on from the box around its node to the node's own outline.
            let mut points = route.points.clone();
            for (node, end) in [(edge.from, false), (edge.to, true)] {
                if let Some(outline) =
                    self.nodes[node].shape.outline(placed.nodes[node]).filter(|_| stands_for[node].is_none())
                {
                    look::meet(&mut points, placed.nodes[node], &outline, end);
                }
            }
            scene.arrow(points, stroke, edge.heads);
        }
        let lines: Vec<&[Point]> = placed.edges.iter().map(|route| route.points.as_slice()).collect();
        let grounds: Vec<(Rect, Paint)> = (self.groups.iter().zip(&placed.groups).enumerate())
            .map(|(nth, (group, rect))| (*rect, group.styling.fill.unwrap_or(look::group_ground(nth))))
            .collect();
        for ((group, rect), ground) in self.groups.iter().zip(&placed.groups).zip(&grounds) {
            look::group_caption(&mut scene, measure, *rect, (&group.title, ground.1), &lines);
        }
        for ((node, rect), shown) in self.nodes.iter().zip(&placed.nodes).zip(&stands_for) {
            if shown.is_some() {
                continue;
            }
            let outline = look::outline();
            let stroke = Stroke {
                paint: node.styling.stroke.unwrap_or(outline.paint),
                width: node.styling.width.unwrap_or(outline.width),
                dash: node.styling.dash.unwrap_or(outline.dash),
            };
            let fill = node.styling.fill.unwrap_or(Paint::Role(Role::Node));
            node.shape.draw(&mut scene, *rect, fill, stroke);
            look::words(&mut scene, *rect, &node.text, Font::LABEL, look::ink_on(fill, node.styling.ink));
        }
        for ((edge, route), plate) in self.edges.iter().zip(&placed.edges).zip(&plates) {
            if edge.weight != Weight::Unseen && route.points.len() >= 2 {
                let ground = look::ground(Rect::around(route.label, *plate), grounds.iter().copied());
                look::on_line(&mut scene, route.label, *plate, &edge.text, ground);
            }
        }
        scene
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Item, Roughly};

    fn parsed(text: &str) -> (Flowchart, Vec<crate::Problem>) {
        let (_, _, mut source) = crate::read(text).expect("a flowchart");
        let chart = read(&mut source);
        (chart, source.problems)
    }

    fn node<'a>(chart: &'a Flowchart, id: &str) -> &'a NodeDef {
        chart.nodes.iter().find(|node| node.id == id).unwrap_or_else(|| panic!("no node {id}"))
    }

    #[test]
    fn every_shape_is_read_from_its_brackets() {
        let (chart, problems) = parsed(
            "flowchart LR\n a[Box] --> b(Round) --> c([Pill]) --> d[[Sub]] --> e[(Data)]\n f((Circle)) --> g(((Twice))) --> h{Choice} --> i{{Hex}}\n \
             j[/Lean/] --> k[\\Back\\] --> l[/Trap\\] --> m[\\Inv/] --> n>Flag]\n o[\"With (brackets) [inside] and a | pipe\"] --> p\n \
             q@{ shape: diamond, label: \"Asked, twice\" } --> r@{shape: cyl}",
        );
        assert_eq!(problems, []);
        assert_eq!(chart.direction, Direction::Right);
        let shapes: Vec<(&str, Shape)> = chart.nodes.iter().map(|node| (node.text.as_str(), node.shape)).collect();
        let expected = [
            ("Box", Shape::Box),
            ("Round", Shape::Round),
            ("Pill", Shape::Pill),
            ("Sub", Shape::Subroutine),
            ("Data", Shape::Database),
            ("Circle", Shape::Circle),
            ("Twice", Shape::Double),
            ("Choice", Shape::Decision),
            ("Hex", Shape::Hexagon),
            ("Lean", Shape::Leaning(true)),
            ("Back", Shape::Leaning(false)),
            ("Trap", Shape::Trapezoid(true)),
            ("Inv", Shape::Trapezoid(false)),
            ("Flag", Shape::Flag),
            ("With (brackets) [inside] and a | pipe", Shape::Box),
            ("p", Shape::Box),
            ("Asked, twice", Shape::Decision),
            ("r", Shape::Database),
        ];
        assert_eq!(shapes, expected);
        assert_eq!(chart.edges.len(), 13);
    }

    #[test]
    fn every_line_is_read_with_its_ends_its_length_and_its_words() {
        let line = |text: &str| {
            let (chart, problems) = parsed(&format!("flowchart TD\n A {text} B"));
            assert_eq!((problems, chart.nodes.len()), (Vec::new(), 2), "{text}");
            let edge = chart.edges[0].clone();
            (edge.weight, edge.heads, edge.span, edge.text)
        };
        let none = String::new;
        assert_eq!(line("-->"), (Weight::Normal, (Head::None, Head::Arrow), 1, none()));
        assert_eq!(line("---"), (Weight::Normal, (Head::None, Head::None), 1, none()));
        assert_eq!(line("----->"), (Weight::Normal, (Head::None, Head::Arrow), 4, none()));
        assert_eq!(line("-----"), (Weight::Normal, (Head::None, Head::None), 3, none()));
        assert_eq!(line("==>"), (Weight::Thick, (Head::None, Head::Arrow), 1, none()));
        assert_eq!(line("===="), (Weight::Thick, (Head::None, Head::None), 2, none()));
        assert_eq!(line("-.->"), (Weight::Dotted, (Head::None, Head::Arrow), 1, none()));
        assert_eq!(line("-...-"), (Weight::Dotted, (Head::None, Head::None), 3, none()));
        assert_eq!(line("~~~"), (Weight::Unseen, (Head::None, Head::None), 1, none()));
        assert_eq!(line("--o"), (Weight::Normal, (Head::None, Head::Dot), 1, none()));
        assert_eq!(line("--x"), (Weight::Normal, (Head::None, Head::Cross), 1, none()));
        assert_eq!(line("<-->"), (Weight::Normal, (Head::Arrow, Head::Arrow), 1, none()));
        assert_eq!(line("o--o"), (Weight::Normal, (Head::Dot, Head::Dot), 1, none()));
        assert_eq!(line("x==x"), (Weight::Thick, (Head::Cross, Head::Cross), 1, none()));
        assert_eq!(line("-->|yes, please|"), (Weight::Normal, (Head::None, Head::Arrow), 1, "yes, please".to_owned()));
        assert_eq!(line("-- no --> "), (Weight::Normal, (Head::None, Head::Arrow), 1, "no".to_owned()));
        assert_eq!(line("-- \"a - b\" ---"), (Weight::Normal, (Head::None, Head::None), 1, "a - b".to_owned()));
        assert_eq!(line("== loud ===>"), (Weight::Thick, (Head::None, Head::Arrow), 2, "loud".to_owned()));
        assert_eq!(line("-. maybe .->"), (Weight::Dotted, (Head::None, Head::Arrow), 1, "maybe".to_owned()));
        // Written without blanks, and names that start as a line's end would.
        let (tight, problems) = parsed("flowchart TD\n A-->B-.->C==>D\n one --> other --> x1 --> ok-then");
        assert_eq!((problems, tight.nodes.len(), tight.edges.len()), (Vec::new(), 8, 6));
        assert_eq!(tight.nodes[7].id, "ok-then");
    }

    #[test]
    fn chains_sets_and_subgraphs_say_what_joins_what() {
        let (chart, problems) = parsed(
            "flowchart TD\n A & B --> C & D\n subgraph back [The back end]\n  direction LR\n  C --> E; E --> F\n  subgraph \"Deep down\"\n   F\n  end\n end\n A --> back\n G",
        );
        assert_eq!(problems, []);
        let joined: Vec<(&str, &str)> = chart
            .edges
            .iter()
            .map(|edge| (chart.nodes[edge.from].id.as_str(), chart.nodes[edge.to].id.as_str()))
            .collect();
        assert_eq!(joined, [("A", "C"), ("A", "D"), ("B", "C"), ("B", "D"), ("C", "E"), ("E", "F"), ("A", "back")]);
        let titles: Vec<(&str, Option<usize>, Option<Direction>)> =
            chart.groups.iter().map(|g| (g.title.as_str(), g.parent, g.direction)).collect();
        assert_eq!(titles, [("The back end", None, Some(Direction::Right)), ("Deep down", Some(0), None)]);
        // A node is in the subgraph it is first named in, or first named in after standing outside.
        let groups: Vec<(&str, Option<usize>)> = chart.nodes.iter().map(|n| (n.id.as_str(), n.group)).collect();
        assert_eq!(
            groups,
            [
                ("A", None),
                ("B", None),
                ("C", Some(0)),
                ("D", None),
                ("E", Some(0)),
                ("F", Some(0)),
                ("back", None),
                ("G", None)
            ]
        );
        // Laid out: the line to the subgraph ends at its frame, and its name is no node of its own.
        let scene = chart.layout(&Roughly, 800.0);
        let said = |words: &str| {
            scene.items.iter().filter(|item| matches!(item, Item::Text { text, .. } if text == words)).count()
        };
        assert_eq!((said("back"), said("The back end"), said("G"), said("Deep down")), (0, 1, 1, 1));
    }

    #[test]
    fn styles_are_laid_over_each_other_as_they_were_asked() {
        let (chart, problems) = parsed(
            "flowchart TD\n classDef default stroke:#111\n classDef hot fill:#f00,color:white\n A:::hot --> B --> C\n class B,C hot\n \
             style C fill:#00f,stroke-width:3px\n linkStyle default stroke:#999\n linkStyle 1 stroke:#0f0,stroke-dasharray:4\n click A callback",
        );
        assert_eq!(problems, []);
        let red = Some(Paint::Rgb(255, 0, 0));
        assert_eq!(
            (node(&chart, "A").styling.fill, node(&chart, "A").styling.stroke),
            (red, Some(Paint::Rgb(17, 17, 17)))
        );
        assert_eq!(node(&chart, "B").styling.ink, Some(Paint::Rgb(255, 255, 255)));
        assert_eq!(
            (node(&chart, "C").styling.fill, node(&chart, "C").styling.width),
            (Some(Paint::Rgb(0, 0, 255)), Some(3.0))
        );
        assert_eq!(chart.edges[0].styling.stroke, Some(Paint::Rgb(153, 153, 153)));
        assert_eq!(
            (chart.edges[1].styling.stroke, chart.edges[1].styling.dash),
            (Some(Paint::Rgb(0, 255, 0)), Some(Dash::Dashed))
        );
        let scene = chart.layout(&Roughly, 800.0);
        assert!(scene.items.iter().any(|item| matches!(item, Item::Rect { fill: Paint::Rgb(0, 0, 255), stroke, .. } if (stroke.width - 3.0).abs() < 0.01)));
    }

    #[test]
    fn what_makes_no_sense_is_said_and_the_rest_is_drawn() {
        let (chart, problems) = parsed(
            "flowchart TD\n A --> B\n B --> [nameless]\n C[never closed --> D\n end\n E -- words that never end\n direction sideways\n \
             F -->\n G --> H\n linkStyle x stroke:red\n classDef lonely",
        );
        let lines: Vec<usize> = problems.iter().map(|problem| problem.line).collect();
        assert_eq!(lines, [3, 4, 5, 6, 7, 8, 10, 11], "{problems:?}");
        assert!(problems[0].text.contains("expected a node") && problems[1].text.contains("never closed"));
        assert_eq!(
            chart.edges.iter().map(|e| (e.from, e.to)).collect::<Vec<_>>(),
            [(0, 1), (chart.nodes.len() - 2, chart.nodes.len() - 1)]
        );
        assert!(chart.layout(&Roughly, 800.0).items.len() > 6);
        // A statement that makes no sense leaves nothing behind: no node, no line, no new words on a node.
        let (chart, problems) =
            parsed("flowchart TD\n A[One] --> B\n this line says nothing\n A[Other] --> C --> oops ]");
        let names: Vec<&str> = chart.nodes.iter().map(|node| node.text.as_str()).collect();
        assert_eq!((names, chart.edges.len(), problems.len()), (vec!["One", "B"], 1, 2));
        // Hostile: a great many nodes, deep nesting, and nothing but strokes.
        let many = (0..2000).fold(String::new(), |text, n| text + &format!(" n{n} --> n{}\n", n + 1));
        let (large, problems) = parsed(&format!("flowchart TD\n{many}"));
        assert!(large.nodes.len() <= MOST && large.edges.len() <= MOST && !problems.is_empty());
        let nested = format!("flowchart TD\n{} A --> B\n", " subgraph s\n".repeat(3_000));
        let (nested, problems) = parsed(&nested);
        assert!(nested.groups.len() == MOST && !problems.is_empty());
        assert!(nested.layout(&Roughly, 800.0).width.is_finite());
        // One too many still ends where its end is.
        let after = format!("flowchart TD\n{} end\n A", " subgraph s\n end\n".repeat(MOST) + " subgraph s\n");
        assert_eq!(parsed(&after).0.nodes[0].group, None);
        // What no node is drawn for is not looked at: every search for a bracket would go through all of the rest.
        let long = format!("flowchart TD\n {}", "A[/x]&".repeat(40_000));
        assert_eq!(parsed(&long).0.nodes.len(), 1);
        for odd in ["--", "-->", "A --", "A -->|", "A[", "A@{", "&", "A & ", "::: x", "A:::", "o--o", "é-->ü"] {
            let (chart, _) = parsed(&format!("flowchart TD\n {odd}"));
            assert!(chart.layout(&Roughly, 800.0).width.is_finite(), "{odd}");
        }
    }

    #[test]
    fn a_node_is_said_again_a_piece_at_a_time() {
        let (chart, problems) = parsed(
            "flowchart LR\n A[Start] --> B{Sure?}\n A@{ shape: stadium }\n B@{ label: \"Quite?\" }\n C@{ shape: cyl }",
        );
        assert_eq!(problems, []);
        let nodes: Vec<(&str, Shape)> = chart.nodes.iter().map(|node| (node.text.as_str(), node.shape)).collect();
        assert_eq!(nodes, [("Start", Shape::Pill), ("Quite?", Shape::Decision), ("C", Shape::Database)]);
    }

    #[test]
    fn a_semicolon_ends_a_statement_and_not_a_character() {
        let (chart, problems) = parsed(
            "graph LR; A{x &lt; 5} --> B[R&amp;D #9829;]; B --> call\n style A fill:#fff; style B fill:#000\n call --> A &B; C --> A",
        );
        assert_eq!((problems, chart.direction), (Vec::new(), Direction::Right));
        assert_eq!((chart.nodes[0].text.as_str(), chart.nodes[1].text.as_str()), ("x < 5", "R&D \u{2665}"));
        assert_eq!((chart.nodes.len(), chart.edges.len()), (4, 5));
        assert_eq!(chart.nodes[1].styling.fill, Some(Paint::Rgb(0, 0, 0)));
        let (_, problems) = parsed("\ngraph LR; A --> B; what is this");
        assert_eq!(problems.iter().map(|problem| problem.line).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn the_words_of_a_line_from_a_node_to_itself_lie_on_nothing_else() {
        for direction in ["TD", "LR"] {
            for (before, after) in
                [("", ""), ("subgraph g\n direction LR\n", "\n end"), ("subgraph g\n direction TB\n", "\n end")]
            {
                let (chart, problems) = parsed(&format!(
                    "flowchart {direction}\n {before} R --> A\n R --> B\n A -->|try it again later| A\n A -->|or never| A\n A --> C{after}"
                ));
                assert_eq!(problems, []);
                chart.layout(&Roughly, 800.0).assert_words_apart(0.0);
            }
        }
    }

    #[test]
    fn a_class_for_a_subgraph_is_the_subgraphs() {
        let (chart, problems) = parsed(
            "flowchart LR\n classDef hot fill:#f00,stroke:#0f0\n subgraph one\n A\n end\n class one hot\n style one stroke:#00f",
        );
        assert_eq!((problems, chart.nodes.len()), (Vec::new(), 1));
        let styling = chart.groups[0].styling;
        assert_eq!((styling.fill, styling.stroke), (Some(Paint::Rgb(255, 0, 0)), Some(Paint::Rgb(0, 0, 255))));
    }

    #[test]
    fn a_line_may_have_a_name_that_is_no_node() {
        // Mermaid's docs: an id before a line, then what it animates or how it bends.
        let (chart, problems) = parsed(
            "flowchart LR\n A e1@==> B\n A e2@-->|miss| C\n B e3@-.-> C\n e1@{ animate: true }\n e2@{ curve: linear }\n \
             classDef animate stroke-dasharray: 9,5\n class e1,e3 animate",
        );
        assert_eq!(problems, []);
        let names: Vec<&str> = chart.nodes.iter().map(|node| node.id.as_str()).collect();
        assert_eq!(names, ["A", "B", "C"]);
        let lines: Vec<(usize, usize, Weight, &str)> =
            chart.edges.iter().map(|edge| (edge.from, edge.to, edge.weight, edge.text.as_str())).collect();
        assert_eq!(lines, [(0, 1, Weight::Thick, ""), (0, 2, Weight::Normal, "miss"), (1, 2, Weight::Dotted, "")]);
        // A name with nothing after it is no line.
        let (_, problems) = parsed("flowchart LR\n A e1@ B");
        assert_eq!(problems.len(), 1);
    }

    #[test]
    fn a_markdown_string_may_run_over_several_lines() {
        let text = "flowchart LR\n    markdown[\"`This **is** _Markdown_`\"]\n    newLines[\"`Line1\n    Line 2\n    Line 3`\"]\n    \
                    markdown --> newLines\n    a(\"`The **cat**\n  in the hat`\") -- \"edge label\" --> b";
        let diagram = crate::parse(text).unwrap();
        assert_eq!(diagram.problems, []);
        let scene = diagram.layout(&Roughly, 720.0);
        let words: Vec<&str> = scene
            .items
            .iter()
            .filter_map(|item| if let Item::Text { text, .. } = item { Some(text.as_str()) } else { None })
            .collect();
        assert!(words.contains(&"Line1\nLine 2\nLine 3") && words.contains(&"The cat\nin the hat"), "{words:?}");
        // One never closed takes no more than its share of what follows.
        let open = format!("flowchart LR\n A[\"`never closed\n{}", "B --> C\n".repeat(100));
        assert!(crate::parse(&open).unwrap().problems.len() <= 2);
    }

    #[test]
    fn quoted_words_between_pipes_may_hold_a_pipe() {
        let (chart, problems) = parsed("flowchart LR\n A -->|\"a | b\"| B");
        assert_eq!((problems, chart.edges[0].text.as_str()), (Vec::new(), "a | b"));
        // Nor do the words of a line end it.
        let (chart, problems) = parsed("flowchart LR\n A -- \"push --force\" --> B == \"a == b\" ==> C");
        let words: Vec<&str> = chart.edges.iter().map(|edge| edge.text.as_str()).collect();
        assert_eq!((problems, words), (Vec::new(), vec!["push --force", "a == b"]));
    }

    #[test]
    fn the_new_shapes_are_drawn_as_the_nearest_shape_there_is() {
        let (chart, problems) = parsed(
            "flowchart LR\n a@{ shape: flag, label: \"Tape\" }\n b@{ shape: odd }\n c@{ shape: lin-cyl }\n d@{ shape: f-circ }",
        );
        assert_eq!(problems, []);
        let shapes: Vec<Shape> = chart.nodes.iter().map(|node| node.shape).collect();
        assert_eq!(shapes, [Shape::Box, Shape::Flag, Shape::Database, Shape::Circle]);
    }

    #[test]
    fn a_colour_for_words_counts_only_on_a_fill_that_was_asked_for() {
        // White words on the theme's own ground would not show in a light theme.
        let text = "flowchart TD\n A[Plain] --> B[Filled]\n style A color:#fff\n style B fill:#000,color:#ff0";
        let scene = crate::parse(text).unwrap().layout(&Roughly, 600.0);
        let ink = |words: &str| {
            scene.items.iter().find_map(|item| match item {
                Item::Text { text, paint, .. } if text == words => Some(*paint),
                _ => None,
            })
        };
        assert_eq!(ink("Plain"), Some(Paint::Role(Role::Ink)));
        assert_eq!(ink("Filled"), Some(Paint::Rgb(255, 255, 0)));
    }

    #[test]
    fn words_on_a_line_stand_on_what_is_under_them() {
        // A patch of the canvas's colour inside a group would show as a dark box.
        let scene = parsed("flowchart LR\n a -->|outside| b\n subgraph Group\n  b -->|inside| c\n end")
            .0
            .layout(&Roughly, 800.0);
        let plates: Vec<Paint> = scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Rect { radius, fill, stroke, .. } if (*radius - 4.0).abs() < 0.01 && stroke.paint.is_none() => {
                    Some(*fill)
                }
                _ => None,
            })
            .collect();
        assert_eq!(plates, [Paint::Role(Role::Canvas), look::group_ground(0)]);
        let (frame, styled) = (Rect::new(0.0, 0.0, 100.0, 100.0), Paint::Rgb(1, 2, 3));
        let inner = (Rect::new(10.0, 10.0, 50.0, 50.0), styled);
        let grounds = [(frame, Paint::Role(Role::Group)), inner];
        assert_eq!(look::ground(Rect::new(20.0, 20.0, 10.0, 10.0), grounds), styled, "the innermost");
        assert_eq!(look::ground(Rect::new(70.0, 70.0, 10.0, 10.0), grounds), Paint::Role(Role::Group));
        assert_eq!(look::ground(Rect::new(95.0, 70.0, 10.0, 10.0), grounds), Paint::Role(Role::Canvas), "half outside");
    }

    #[test]
    fn a_flowchart_is_drawn_with_everything_in_its_place() {
        let chart = crate::parse(
            "flowchart TD\n A[Start] -->|go| B{Sure?}\n B -- yes --> C[(Store)]\n B -- no --> A\n C --> C",
        )
        .unwrap();
        assert_eq!(chart.problems, []);
        let scene = chart.layout(&Roughly, 800.0);
        let all = Rect::new(0.0, 0.0, scene.width, scene.height);
        assert!(all.holds(scene.bounds(&Roughly).unwrap(), 0.01));
        for words in ["Start", "Sure?", "Store", "go", "yes", "no"] {
            assert!(scene.items.iter().any(|item| matches!(item, Item::Text { text, .. } if text == words)), "{words}");
        }
        let lines = scene
            .items
            .iter()
            .filter(|item| matches!(item, Item::Line { stroke, .. } if stroke.paint == Paint::Role(Role::Edge)))
            .count();
        assert!(lines >= 4, "{lines}");
    }
}
