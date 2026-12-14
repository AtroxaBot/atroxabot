//! Class diagrams (`classDiagram`): classes with their attributes and methods, and the relations
//! between them, parents drawn over their children and wholes over their parts.
//!
//! What is read: `class Name`, with `~T~` for its generics, `["Words"]` for what it shows,
//! `:::class`, `<<annotation>>` and a `{ … }` of members, one a line; `Name : member`;
//! `<<interface>> Name`; a member's visibility (`+ - # ~`) as written, a method's return type,
//! `$` and `*` passed over (a font here underlines and slants nothing); relations both ways round
//! (`<|--`, `*--`, `o--`, `-->`, `--`, `..>`, `..|>`, `..`, `()--` and the two-way `<|--|>`,
//! `<-->`, …) with a cardinality in quotes at either end and words after a `:`;
//! `namespace Name { … }`, with a label (`Name["Words"]`) and nested inside each other or by
//! dots (`A.B` is `B` in `A`); `direction`; `note "words"` and `note for Name "words"`; `classDef`,
//! `cssClass`, `style` and `:::`. `link`, `click` and `callback` are passed over: a diagram here
//! starts nothing.

use std::collections::HashMap;

use crate::graph::{Direction, Edge, End, Graph, Group, Node};
use crate::look;
use crate::note::{self, Aside};
use crate::scene::{Align, Dash, Font, Head, Measure, Paint, Point, Rect, Role, Scene, Stroke};
use crate::text::{self, Styling};
use crate::{Chart, Source};

/// The most classes drawn, and twice as many relations: a larger diagram is cut off, and says so.
const MOST: usize = 400;
/// The most members one class shows.
const MEMBERS: usize = 80;
/// The most characters kept of one member.
const LONGEST: usize = 160;
/// The deepest namespaces are nested.
const DEEPEST: usize = 12;
/// No class is narrower than this.
const NARROWEST: f32 = 96.0;
/// Over and under the name (and its annotation).
const HEAD_PAD: f32 = 9.0;
/// Over and under the rows of a compartment.
const ROWS_PAD: f32 = 7.0;
/// From a box's left edge to its members.
const INSET: f32 = 12.0;
/// How far a cardinality stands from its line, and from the box its line meets.
const COUNT_GAP: (f32, f32) = (8.0, 4.0);
/// How many looks at a line or a box the cardinalities of one diagram may take to find free places.
const COUNT_LOOKS: usize = 400_000;

/// A class, as the text says it.
#[derive(Debug, Clone, PartialEq)]
struct ClassDef {
    /// The name the text calls it by.
    id: String,
    /// The words it shows: its name, with its generics.
    name: String,
    /// What kind of class it is (`interface`), shown over its name.
    annotation: Option<String>,
    attributes: Vec<String>,
    methods: Vec<String>,
    /// The namespace it is in.
    group: Option<usize>,
    classes: Vec<String>,
    styling: Styling,
    /// The note about it.
    note: String,
}

/// A namespace: classes drawn together under its name.
#[derive(Debug, Clone, PartialEq)]
struct Namespace {
    /// What it shows: its label, or the last part of its name.
    name: String,
    /// Its whole name (`Company.Engineering`), by which it is found again.
    path: String,
    parent: Option<usize>,
}

/// A relation between two classes, turned so that it runs from the one drawn above (a parent,
/// a whole) to the one below.
#[derive(Debug, Clone, PartialEq)]
struct Relation {
    from: usize,
    to: usize,
    /// What stands at its `from` end and at its `to` end.
    heads: (Head, Head),
    /// It is drawn dashed: a dependency, a realisation.
    dashed: bool,
    text: String,
    /// The cardinality at its `from` end and at its `to` end; empty for none.
    counts: (String, String),
}

/// A class diagram, read.
#[derive(Debug, Default)]
struct ClassChart {
    direction: Direction,
    classes: Vec<ClassDef>,
    namespaces: Vec<Namespace>,
    relations: Vec<Relation>,
    /// The notes that are about no class.
    notes: Vec<String>,
}

/// Reads a class diagram.
pub(crate) fn parse(source: &mut Source) -> Box<dyn Chart> {
    Box::new(read(source))
}

/// Reads a class diagram's lines.
fn read(source: &mut Source) -> ClassChart {
    let mut chart =
        ClassChart { direction: Direction::named(source.header).unwrap_or_default(), ..ClassChart::default() };
    let mut reader = Reader::default();
    let lines = std::mem::take(&mut source.lines);
    for line in &lines {
        if let Err(problem) = reader.statement(line.text, &mut chart) {
            source.problem(line.number, problem);
        }
    }
    let last = lines.last().map_or(1, |line| line.number);
    if !reader.open.is_empty() {
        source.problem(last, "a class or a namespace that is never closed with }");
    }
    if chart.classes.len() >= MOST || chart.relations.len() >= 2 * MOST {
        source.problem(last, format!("only the first {MOST} classes and {} relations are drawn", 2 * MOST));
    }
    reader.finish(&mut chart);
    chart
}

/// What a `{` opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Open {
    /// A namespace, or `None` for one nested too deep.
    Namespace(Option<usize>),
    /// The members of a class.
    Body(usize),
}

/// What is known while a class diagram is read.
#[derive(Default)]
struct Reader {
    /// Each class's place in the diagram, by its name.
    named: HashMap<String, usize>,
    /// What is open, the innermost last.
    open: Vec<Open>,
    /// What each `classDef` asks for.
    classes: HashMap<String, Styling>,
    /// What `style` asks for, by a class's name: laid over its classes.
    styles: Vec<(String, Styling)>,
}

impl Reader {
    fn statement(&mut self, statement: &str, chart: &mut ClassChart) -> Result<(), String> {
        if let Some(&Open::Body(class)) = self.open.last() {
            if statement == "}" {
                self.open.pop();
            } else if let Some(annotation) = annotation(statement) {
                chart.classes[class].annotation = Some(annotation);
            } else {
                add_member(&mut chart.classes[class], statement)?;
            }
            return Ok(());
        }
        let (word, rest) = statement.split_once(char::is_whitespace).unwrap_or((statement, ""));
        let rest = rest.trim();
        match word {
            "}" if rest.is_empty() => {
                self.open.pop().ok_or("a } that closes nothing")?;
            }
            "namespace" => {
                let name = rest.strip_suffix('{').ok_or("a namespace opens with {")?.trim();
                // `Auth["Authentication Service"]`: a label it shows in place of its name.
                let (name, label) = match name.split_once('[') {
                    Some((name, label)) if label.ends_with(']') => {
                        (name.trim(), Some(text::label(&label[..label.len() - 1])))
                    }
                    _ => (name, None),
                };
                if name.is_empty() {
                    return Err("a namespace needs a name".to_owned());
                }
                if self.open.len() >= DEEPEST {
                    self.open.push(Open::Namespace(None));
                    return Err("namespaces nested this deep are drawn in the one around them".to_owned());
                }
                let opened = self.space(name, label, chart);
                self.open.push(Open::Namespace(opened));
                if opened.is_none() {
                    return Err("namespaces nested this deep are drawn in the one around them".to_owned());
                }
            }
            "class" => self.declare(rest, chart)?,
            "direction" => {
                chart.direction =
                    Direction::named(rest).ok_or_else(|| format!("{} is no direction", text::clip(rest)))?;
            }
            "note" => self.note(rest, chart)?,
            "classDef" => {
                let (names, properties) =
                    rest.split_once(char::is_whitespace).ok_or("a classDef needs a name and what it sets")?;
                for name in names.split(',') {
                    self.classes.insert(name.trim().to_owned(), Styling::read(properties));
                }
            }
            "cssClass" => {
                let (ids, class) = rest.rsplit_once(char::is_whitespace).ok_or("cssClass needs classes and a class")?;
                for id in text::label(ids).split(',') {
                    let class_def = self.class(id.trim(), chart)?;
                    chart.classes[class_def].classes.push(class.trim().trim_end_matches(';').to_owned());
                }
            }
            "style" => {
                let (id, properties) =
                    rest.split_once(char::is_whitespace).ok_or("style needs a class and what it sets")?;
                self.styles.push((id.trim().to_owned(), Styling::read(properties)));
            }
            // What a browser would act on: nothing here does.
            "link" | "click" | "callback" => {}
            _ if statement.starts_with("<<") => {
                let (annotation_words, id) = statement.split_once(">>").ok_or("a << that is never closed with >>")?;
                let class = self.class(id.trim(), chart)?;
                chart.classes[class].annotation = annotation(&format!("{annotation_words}>>"));
            }
            _ => self.relation(statement, chart)?,
        }
        Ok(())
    }

    /// The namespace `name` (`A.B.C` nests `C` in `B` in `A`) in the one that is open: the one
    /// there is, or new ones; `None` past as many as are drawn.
    fn space(&mut self, name: &str, label: Option<String>, chart: &mut ClassChart) -> Option<usize> {
        let mut at = self.namespace();
        let parts: Vec<&str> = name.split('.').map(str::trim).filter(|part| !part.is_empty()).collect();
        for (index, part) in parts.iter().enumerate() {
            let path = match at {
                Some(parent) => format!("{}.{part}", chart.namespaces[parent].path),
                None => (*part).to_owned(),
            };
            let found = chart.namespaces.iter().position(|space| space.path == path);
            let here = match found {
                Some(here) => here,
                None if chart.namespaces.len() < MOST && index < DEEPEST => {
                    chart.namespaces.push(Namespace { name: text::label(part), path, parent: at });
                    chart.namespaces.len() - 1
                }
                None => return None,
            };
            at = Some(here);
        }
        if let (Some(here), Some(label)) = (at, label.filter(|label| !label.is_empty())) {
            chart.namespaces[here].name = label;
        }
        at
    }

    /// The namespace that is open, if any.
    fn namespace(&self) -> Option<usize> {
        self.open.iter().rev().find_map(|open| match open {
            Open::Namespace(namespace) => *namespace,
            Open::Body(_) => None,
        })
    }

    /// `class Name~T~["Words"]:::class <<annotation>> {`.
    fn declare(&mut self, rest: &str, chart: &mut ClassChart) -> Result<(), String> {
        let (mut rest, opens, closes) = match rest.strip_suffix("{}") {
            Some(before) => (before.trim_end(), true, true),
            None => match rest.strip_suffix('{') {
                Some(before) => (before.trim_end(), true, false),
                None => (rest, false, false),
            },
        };
        let (id, after) = name(rest).ok_or_else(|| format!("\"{}\" is no class's name", text::clip(rest)))?;
        rest = after;
        let mut shown = None;
        if let Some(after) = rest.strip_prefix('~') {
            // The generics: up to the `~` that closes them, before the words or the classes.
            let end = ["[", ":::", "<<"].iter().filter_map(|stop| after.find(stop)).min().unwrap_or(after.len());
            let close = after[..end].rfind('~').ok_or("generics that are never closed with ~")?;
            shown = Some(format!("{id}<{}>", generic(&after[..close])));
            rest = after[close + 1..].trim_start();
        }
        if let Some(after) = rest.strip_prefix('[') {
            let close = after.rfind(']').ok_or("words that are never closed with ]")?;
            shown = Some(text::label(&after[..close])).filter(|words| !words.is_empty()).or(shown);
            rest = after[close + 1..].trim_start();
        }
        let mut classes = Vec::new();
        while let Some(after) = rest.strip_prefix(":::") {
            let end = after.find(char::is_whitespace).unwrap_or(after.len());
            classes.push(after[..end].to_owned());
            rest = after[end..].trim_start();
        }
        let marked = annotation(rest);
        if marked.is_none() && !rest.is_empty() {
            return Err(format!("did not understand \"{}\"", text::clip(rest)));
        }
        let class = self.named_class(id, chart)?;
        let known = &mut chart.classes[class];
        if let Some(shown) = shown {
            known.name = shown;
        }
        if marked.is_some() {
            known.annotation = marked;
        }
        known.classes.extend(classes);
        // Declared in a namespace, it is in that namespace, wherever it was named first.
        if known.group.is_none() {
            known.group = self.namespace();
        }
        if opens && !closes {
            self.open.push(Open::Body(class));
        }
        Ok(())
    }

    /// `note for Name "words"`, or `note "words"` about no class.
    fn note(&mut self, rest: &str, chart: &mut ClassChart) -> Result<(), String> {
        if let Some(after) = rest.strip_prefix("for ") {
            let after = after.trim_start();
            let end = after.find(char::is_whitespace).ok_or("a note for a class needs words")?;
            let class = self.class(&after[..end], chart)?;
            let words = text::label(&after[end..]);
            return text::add_line(&mut chart.classes[class].note, &words);
        }
        if !rest.starts_with('"') {
            return Err("a note's words stand in quotes".to_owned());
        }
        if chart.notes.len() >= MOST {
            return Err("too many notes".to_owned());
        }
        chart.notes.push(text::label(rest));
        Ok(())
    }

    /// `A "1" *-- "many" B : words`, `Name : member`, or a class by itself.
    fn relation(&mut self, statement: &str, chart: &mut ClassChart) -> Result<(), String> {
        let (head, words) = split_words(statement);
        let Some(link) = link(head) else {
            if let Some(member) = words {
                let class = self.class(head.trim(), chart)?;
                return add_member(&mut chart.classes[class], member);
            }
            self.class(head.trim(), chart)?;
            return Ok(());
        };
        if chart.relations.len() >= 2 * MOST {
            return Err("too many relations".to_owned());
        }
        let (left, left_count) = end(&head[..link.span.0], true)?;
        let (right, right_count) = end(&head[link.span.1..], false)?;
        let left = self.class(left, chart)?;
        let right = self.class(right, chart)?;
        // The parent or the whole goes first, over what it is made of; else what leads to the
        // other, which an arrow points at.
        let over = |head: Head| matches!(head, Head::Triangle | Head::Diamond(_));
        let points = |head: Head| matches!(head, Head::Open | Head::Ring);
        let (a, b) = link.heads;
        let turned = (over(b) && !over(a)) || (!over(a) && !over(b) && points(a) && !points(b));
        let relation = if turned {
            Relation {
                from: right,
                to: left,
                heads: (b, a),
                dashed: link.dashed,
                text: String::new(),
                counts: (right_count, left_count),
            }
        } else {
            Relation {
                from: left,
                to: right,
                heads: (a, b),
                dashed: link.dashed,
                text: String::new(),
                counts: (left_count, right_count),
            }
        };
        chart.relations.push(Relation { text: words.map(text::label).unwrap_or_default(), ..relation });
        Ok(())
    }

    /// The class that `text` names: the one there is, or a new one in the namespace that is open.
    fn class(&mut self, text: &str, chart: &mut ClassChart) -> Result<usize, String> {
        let (id, rest) =
            name(text.trim()).ok_or_else(|| format!("\"{}\" is no class's name", text::clip(text.trim())))?;
        // Generics or classes after a name that is used, not declared, change nothing.
        let rest = rest.trim_start();
        if !(rest.is_empty() || rest.starts_with('~') || rest.starts_with(":::")) {
            return Err(format!("\"{}\" is no class's name", text::clip(text.trim())));
        }
        self.named_class(id, chart)
    }

    /// The class called `id`: the one there is, or a new one in the namespace that is open.
    fn named_class(&mut self, id: &str, chart: &mut ClassChart) -> Result<usize, String> {
        if let Some(&class) = self.named.get(id) {
            return Ok(class);
        }
        if chart.classes.len() >= MOST {
            return Err("too many classes".to_owned());
        }
        chart.classes.push(ClassDef {
            id: id.to_owned(),
            name: text::name(id),
            annotation: None,
            attributes: Vec::new(),
            methods: Vec::new(),
            group: self.namespace(),
            classes: Vec::new(),
            styling: Styling::default(),
            note: String::new(),
        });
        self.named.insert(id.to_owned(), chart.classes.len() - 1);
        Ok(chart.classes.len() - 1)
    }

    /// Everything read: each class gets the styling that was asked for it, in the order Mermaid
    /// lays them over each other (the `default` class, its classes, its own `style`).
    fn finish(self, chart: &mut ClassChart) {
        let class = |name: &str| self.classes.get(name).copied().unwrap_or_default();
        for def in &mut chart.classes {
            let mut styling = class("default");
            for name in &def.classes {
                styling = styling.with(class(name));
            }
            def.styling = styling;
        }
        for (id, styling) in &self.styles {
            if let Some(&class) = self.named.get(id) {
                chart.classes[class].styling = chart.classes[class].styling.with(*styling);
            }
        }
    }
}

/// A class's name at the start of `text`, and what follows it: a run of letters, digits, `_`,
/// `-` and `.`, or anything between backticks.
fn name(text: &str) -> Option<(&str, &str)> {
    if let Some(quoted) = text.strip_prefix('`') {
        let close = quoted.find('`')?;
        let id = quoted[..close].trim();
        return (!id.is_empty()).then(|| (id, &quoted[close + 1..]));
    }
    let end = text.find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))).unwrap_or(text.len());
    let id = &text[..end];
    (!id.is_empty() && !id.starts_with(['-', '.'])).then(|| (id, &text[end..]))
}

/// `<<interface>>` as it is shown: `«interface»`.
fn annotation(text: &str) -> Option<String> {
    let inner = text.trim().strip_prefix("<<")?.strip_suffix(">>")?.trim();
    (!inner.is_empty() && inner.len() <= 40).then(|| format!("«{inner}»"))
}

/// Adds a member to `class`: a method if it has `(`, else an attribute.
fn add_member(class: &mut ClassDef, raw: &str) -> Result<(), String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(());
    }
    if class.attributes.len() + class.methods.len() >= MEMBERS {
        return Err(format!("only the first {MEMBERS} members of a class are shown"));
    }
    let (shown, method) = member(raw);
    if method {
        class.methods.push(shown);
    } else {
        class.attributes.push(shown);
    }
    Ok(())
}

/// A member as it is shown, and whether it is a method: its generics as `<T>`, a method's
/// return type after a `:`, and the `$` and `*` that mark it static or abstract left out.
fn member(raw: &str) -> (String, bool) {
    let raw: String = raw.chars().take(LONGEST).collect();
    let marks = ['$', '*'];
    if let (Some(open), Some(close)) = (raw.find('('), raw.rfind(')'))
        && open < close
    {
        let call = &raw[..=close];
        let returns = raw[close + 1..].trim().trim_matches(marks).trim();
        let shown = if returns.is_empty() { call.to_owned() } else { format!("{call}: {returns}") };
        return (generic(&shown), true);
    }
    (generic(raw.trim_end_matches(marks).trim_end()), raw.contains('('))
}

/// `List~int~` as `List<int>`: a `~` that stands between a word and the next opens, any other
/// closes what is open (and one that closes nothing stays as it is).
fn generic(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut depth = 0_usize;
    let mut out = String::with_capacity(text.len());
    for (at, &c) in chars.iter().enumerate() {
        if c != '~' {
            out.push(c);
            continue;
        }
        let opens = at > 0 && word(chars[at - 1]) && chars.get(at + 1).copied().is_some_and(word);
        if opens {
            depth += 1;
            out.push('<');
        } else if depth > 0 {
            depth -= 1;
            out.push('>');
        } else {
            out.push('~');
        }
    }
    out
}

/// What stands before the first `:` outside quotes that starts no class (`:::`), and the
/// words after it.
fn split_words(text: &str) -> (&str, Option<&str>) {
    let mut quoted = false;
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'"' => quoted = !quoted,
            b':' if !quoted && text[at..].starts_with(":::") => at += 2,
            b':' if !quoted => return (&text[..at], Some(text[at + 1..].trim())),
            _ => {}
        }
        at += 1;
    }
    (text, None)
}

/// A relation's line, as it stands in a statement.
struct Link {
    /// Where it starts and ends in the statement, in bytes.
    span: (usize, usize),
    /// What stands at its left end and at its right end.
    heads: (Head, Head),
    dashed: bool,
}

/// The line of a relation in `text`, if there is one: `--` or `..` outside quotes, with what
/// stands at either end of it.
fn link(text: &str) -> Option<Link> {
    let bytes = text.as_bytes();
    let mut quoted = false;
    let mut start = None;
    for at in 0..bytes.len().saturating_sub(1) {
        match bytes[at] {
            b'"' => quoted = !quoted,
            b'-' | b'.' if !quoted && bytes[at + 1] == bytes[at] => {
                start = Some(at);
                break;
            }
            _ => {}
        }
    }
    let start = start?;
    let dashed = bytes[start] == b'.';
    let end = start + bytes[start..].iter().take_while(|&&b| b == bytes[start]).count();
    // An `o` is a head only where it stands apart from a name.
    let apart = |at: Option<&u8>| at.is_none_or(|b| b.is_ascii_whitespace() || *b == b'"');
    let before = &text[..start];
    let (left, from) = if before.ends_with("<|") {
        (Head::Triangle, start - 2)
    } else if before.ends_with("()") {
        (Head::Ring, start - 2)
    } else {
        match before.as_bytes().last() {
            Some(b'*') => (Head::Diamond(true), start - 1),
            Some(b'<') => (Head::Open, start - 1),
            Some(b'o') if apart(start.checked_sub(2).and_then(|at| bytes.get(at))) => (Head::Diamond(false), start - 1),
            _ => (Head::None, start),
        }
    };
    let after = &text[end..];
    let (right, to) = if after.starts_with("|>") {
        (Head::Triangle, end + 2)
    } else if after.starts_with("()") {
        (Head::Ring, end + 2)
    } else {
        match after.as_bytes().first() {
            Some(b'*') => (Head::Diamond(true), end + 1),
            Some(b'>') => (Head::Open, end + 1),
            Some(b'o') if apart(bytes.get(end + 1)) => (Head::Diamond(false), end + 1),
            _ => (Head::None, end),
        }
    };
    Some(Link { span: (from, to), heads: (left, right), dashed })
}

/// One end of a relation: the class's name and its cardinality, which stands in quotes on the
/// line's side of the name (after it on the `left`, before it on the right).
fn end(text: &str, left: bool) -> Result<(&str, String), String> {
    let text = text.trim();
    let (id, count) = if left {
        match text.strip_suffix('"').and_then(|inner| inner.rfind('"').map(|open| (inner, open))) {
            Some((inner, open)) => (inner[..open].trim(), text::label(&inner[open + 1..])),
            None => (text, String::new()),
        }
    } else {
        match text.strip_prefix('"').and_then(|inner| inner.find('"').map(|close| (inner, close))) {
            Some((inner, close)) => (inner[close + 1..].trim(), text::label(&inner[..close])),
            None => (text, String::new()),
        }
    };
    if id.is_empty() {
        return Err("a relation needs a class at either end".to_owned());
    }
    Ok((id, count))
}

/// How a class is drawn, worked out once for a layout.
struct Card {
    /// How tall its name is with its annotation, padding included.
    head: f32,
    /// How tall each of its members is, its attributes then its methods.
    rows: [Vec<f32>; 2],
    /// Its own size, without its note.
    size: (f32, f32),
    /// Its note.
    aside: Aside,
    /// The flow goes sideways.
    stacked: bool,
}

impl Card {
    /// How `class` is drawn, in a diagram that flows sideways (`stacked`) or not.
    fn new(measure: &dyn Measure, class: &ClassDef, stacked: bool) -> Self {
        let name = measure.text(&class.name, Font::STRONG, Some(look::WRAP));
        let marked = class.annotation.as_ref().map_or((0.0, 0.0), |words| measure.text(words, Font::SMALL, None));
        let mut wide = name.0.max(marked.0) + 2.0 * look::PAD.0;
        let head = (2.0 * HEAD_PAD + name.1 + marked.1).ceil();
        let mut tall = head;
        let rows = [&class.attributes, &class.methods].map(|members| {
            let sizes: Vec<(f32, f32)> = members.iter().map(|member| measure.text(member, Font::MONO, None)).collect();
            if !sizes.is_empty() {
                wide = sizes.iter().map(|size| size.0 + 2.0 * INSET).fold(wide, f32::max);
                tall += 2.0 * ROWS_PAD + sizes.iter().map(|size| size.1).sum::<f32>();
            }
            sizes.into_iter().map(|size| size.1).collect()
        });
        let size = (wide.max(NARROWEST).ceil(), tall.max(look::SMALLEST.1).ceil());
        Self { head, rows, size, aside: Aside::new(measure, ["", &class.note], stacked).hanging(), stacked }
    }

    /// The class's own box, in the middle of the box `rect` it was given with its note.
    /// Classes of a layer stand flush at its start (their tops, or their left edges where the
    /// flow goes sideways), not around its middle: rows of boxes read cleaner so.
    fn core(&self, rect: Rect) -> Rect {
        let (w, h) = self.size;
        if self.stacked {
            Rect::new(rect.x, (rect.y + (rect.h - h) * 0.5).round(), w, h)
        } else {
            Rect::new((rect.x + (rect.w - w) * 0.5).round(), rect.y, w, h)
        }
    }

    /// Draws `class` in `rect`: its name over its attributes over its methods, each part
    /// parted from the one before by a rule.
    fn draw(&self, scene: &mut Scene, class: &ClassDef, rect: Rect) {
        let outline = look::outline();
        let stroke = Stroke {
            paint: class.styling.stroke.unwrap_or(outline.paint),
            width: class.styling.width.unwrap_or(outline.width),
            dash: class.styling.dash.unwrap_or(outline.dash),
        };
        let fill = class.styling.fill.unwrap_or(Paint::Role(Role::Node));
        let ink = look::ink_on(fill, class.styling.ink);
        let quiet = if matches!(fill, Paint::Rgb(..)) { ink } else { Role::Muted.into() };
        scene.rect(rect, look::RADIUS, fill, stroke);
        // The annotation hangs from the top of the box, the name stands on the bottom of its part.
        let middle = rect.center().x;
        if let Some(words) = &class.annotation {
            let at = Point::new(middle, rect.y + HEAD_PAD);
            scene.text_at(at, (Align::Middle, Align::Start), words.as_str(), Font::SMALL, quiet, None);
        }
        let at = Point::new(middle, rect.y + self.head - HEAD_PAD);
        scene.text_at(at, (Align::Middle, Align::End), &class.name, Font::STRONG, ink, Some(look::WRAP));
        let rule = Stroke { paint: stroke.paint, width: 1.0, dash: Dash::Solid };
        let mut top = rect.y + self.head;
        for (members, heights) in [&class.attributes, &class.methods].into_iter().zip(&self.rows) {
            if members.is_empty() {
                continue;
            }
            let line = top.round();
            scene.line(vec![Point::new(rect.x, line), Point::new(rect.right(), line)], rule);
            let mut row = top + ROWS_PAD;
            for (member, tall) in members.iter().zip(heights) {
                let at = Point::new(rect.x + INSET, row);
                scene.text_at(at, (Align::Start, Align::Start), member.as_str(), Font::MONO, ink, None);
                row += tall;
            }
            top = row + ROWS_PAD;
        }
    }
}

impl ClassChart {
    /// The namespaces from `namespace` out to the outermost.
    fn around(&self, namespace: Option<usize>) -> Vec<usize> {
        let mut chain = Vec::new();
        let mut at = namespace;
        while let Some(here) = at.filter(|_| chain.len() <= self.namespaces.len()) {
            chain.push(here);
            at = self.namespaces.get(here).and_then(|namespace| namespace.parent);
        }
        chain
    }

    /// What the words on a relation stand on: the innermost namespace both its classes are in,
    /// or the canvas.
    fn ground(&self, relation: &Relation) -> Paint {
        let theirs = self.around(self.classes[relation.to].group);
        let shared = self.around(self.classes[relation.from].group).into_iter().find(|group| theirs.contains(group));
        shared.map_or(Paint::Role(Role::Canvas), look::group_ground)
    }
}

impl Chart for ClassChart {
    fn layout(&self, measure: &dyn Measure, _: f32) -> Scene {
        let stacked = matches!(self.direction, Direction::Left | Direction::Right);
        let cards: Vec<Card> = self.classes.iter().map(|class| Card::new(measure, class, stacked)).collect();
        let mut nodes: Vec<Node> = self
            .classes
            .iter()
            .zip(&cards)
            .map(|(class, card)| Node { size: card.aside.around(card.size), group: class.group, pointed: false })
            .collect();
        let free: Vec<String> =
            self.notes.iter().map(|words| note::wrapped(measure, words, Font::SMALL, look::WRAP - 20.0)).collect();
        nodes.extend(free.iter().map(|lines| Node { size: note::size(measure, lines), group: None, pointed: false }));
        let plates: Vec<(f32, f32)> = self.relations.iter().map(|r| look::plate(measure, &r.text)).collect();
        let graph = Graph {
            direction: self.direction,
            nodes,
            groups: self
                .namespaces
                .iter()
                .map(|namespace| Group {
                    parent: namespace.parent,
                    label: look::caption(measure, &namespace.name),
                    direction: None,
                })
                .collect(),
            edges: self
                .relations
                .iter()
                .zip(&plates)
                .map(|(r, plate)| Edge { from: End::Node(r.from), to: End::Node(r.to), label: *plate, span: 1 })
                .collect(),
        };
        let mut graph = graph;
        // Every class as deep as the deepest of its layer, so that they all start alike: the
        // layers are found by laying the graph out once (how deep a node is changes no layer).
        let first = graph.place();
        let layer = |rect: &Rect| (if stacked { rect.center().x } else { rect.center().y }).round() as i64;
        let deep = |size: (f32, f32)| if stacked { size.0 } else { size.1 };
        let mut deepest: HashMap<i64, f32> = HashMap::new();
        for (rect, node) in first.nodes.iter().zip(&graph.nodes).take(self.classes.len()) {
            let most = deepest.entry(layer(rect)).or_insert(0.0);
            *most = most.max(deep(node.size));
        }
        for (rect, node) in first.nodes.iter().zip(&mut graph.nodes).take(self.classes.len()) {
            let most = deepest.get(&layer(rect)).copied().unwrap_or(0.0);
            if stacked { node.size.0 = most } else { node.size.1 = most }
        }
        let placed = graph.place();
        let (boxes, frames) = (&placed.nodes, &placed.groups);
        let cores: Vec<Rect> = cards.iter().zip(boxes).map(|(card, rect)| card.core(*rect)).collect();
        let mut routes: Vec<Vec<Point>> = self
            .relations
            .iter()
            .zip(&placed.edges)
            .map(|(relation, route)| {
                let mut points = route.points.clone();
                for (class, end) in [(relation.from, false), (relation.to, true)] {
                    look::meet(&mut points, boxes[class], &look::rounded(cores[class], look::RADIUS), end);
                }
                points
            })
            .collect();
        let (shared, heads) = share_heads(&self.relations, &mut routes);

        let mut scene = Scene::default();
        for (nth, rect) in frames.iter().enumerate() {
            look::group(&mut scene, *rect, nth);
        }
        for ((relation, points), shared) in self.relations.iter().zip(&routes).zip(&shared) {
            let stroke = if relation.dashed { look::edge().dashed(Dash::Dashed) } else { look::edge() };
            let start = if *shared == Share::Own { relation.heads.0 } else { Head::None };
            scene.arrow(points.clone(), stroke, (start, relation.heads.1));
        }
        for (head, tip, from) in heads {
            scene.head(head, tip, from, look::edge());
        }
        let lines: Vec<&[Point]> = routes.iter().map(Vec::as_slice).collect();
        for (nth, (namespace, rect)) in self.namespaces.iter().zip(frames).enumerate() {
            look::group_caption(&mut scene, measure, *rect, (&namespace.name, look::group_ground(nth)), &lines);
        }
        // What a cardinality must stay clear of: every box, note and plate of words.
        let mut taken: Vec<Rect> = cores.clone();
        for ((class, card), core) in self.classes.iter().zip(&cards).zip(&cores) {
            card.draw(&mut scene, class, *core);
            card.aside.draw(&mut scene, *core);
            taken.extend(card.aside.rects(*core));
        }
        for (lines, rect) in free.iter().zip(&boxes[self.classes.len()..]) {
            note::draw(&mut scene, *rect, lines);
            taken.push(*rect);
        }
        for ((relation, route), plate) in self.relations.iter().zip(&placed.edges).zip(&plates) {
            let at = route.label;
            look::on_line_over(&mut scene, at, *plate, &relation.text, self.ground(relation));
            if plate.0 > 0.0 {
                taken.push(Rect::around(at, *plate));
            }
        }
        // A free place is looked for among every line, for every cardinality: where that is more
        // than is quick, each stands in the first place tried.
        let ends = self.relations.iter().flat_map(|relation| [&relation.counts.0, &relation.counts.1]);
        let asked = ends.filter(|words| !words.is_empty()).count();
        let stretches: usize = lines.iter().map(|line| line.len()).sum();
        let looked = asked.saturating_mul(stretches + taken.len()) <= COUNT_LOOKS;
        for ((relation, points), shared) in self.relations.iter().zip(&routes).zip(&shared) {
            // A shared head has its cardinality once, by its tip.
            let start = match shared {
                Share::Own => points.clone(),
                Share::Lead(tip) => [vec![*tip], points.clone()].concat(),
                Share::Follow => Vec::new(),
            };
            for (words, points, last) in [(&relation.counts.0, &start, false), (&relation.counts.1, points, true)] {
                let (lines, boxes): (&[&[Point]], &[Rect]) = if looked { (&lines, &taken) } else { (&[], &[]) };
                if let Some(rect) = count(measure, points, last, words, lines, boxes) {
                    scene.text(rect.center(), words.as_str(), Font::SMALL, Role::Muted);
                    taken.push(rect);
                }
            }
        }
        scene
    }
}

/// What lines that may share a head have alike: the class they leave, the way they leave it,
/// the head, whether they are dashed, and the cardinality at the head.
type Bundle<'a> = (usize, (i8, i8), Head, bool, &'a str);

/// Whether a relation's line has the head at its start to itself.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Share {
    /// It does.
    Own,
    /// It shares it, and its cardinality stands for all that do: the head's tip.
    Lead(Point),
    /// It shares it.
    Follow,
}

/// Lets the lines that leave one side of a class under the same head (the children of one
/// parent, the parts of one whole) share that head: one triangle with the lines branching from
/// its base, not a row of triangles side by side. Returns how each relation's start is drawn,
/// and each shared head: what it is, its tip, and a point it points away from.
fn share_heads(relations: &[Relation], routes: &mut [Vec<Point>]) -> (Vec<Share>, Vec<(Head, Point, Point)>) {
    let mut shared = vec![Share::Own; relations.len()];
    let mut heads = Vec::new();
    // The relations that leave a class's side under one head, drawn alike.
    let mut bundles: Vec<(Bundle, Vec<usize>)> = Vec::new();
    for (index, (relation, points)) in relations.iter().zip(routes.iter()).enumerate() {
        let head = relation.heads.0;
        let [first, second, ..] = points[..] else { continue };
        if !matches!(head, Head::Triangle | Head::Diamond(_)) || relation.from == relation.to {
            continue;
        }
        let (dx, dy) = (second.x - first.x, second.y - first.y);
        let out = if dx.abs() > dy.abs() { (dx.signum() as i8, 0) } else { (0, dy.signum() as i8) };
        let key = (relation.from, out, head, relation.dashed, relation.counts.0.as_str());
        match bundles.iter_mut().find(|(known, _)| *known == key) {
            Some((_, members)) => members.push(index),
            None => bundles.push((key, vec![index])),
        }
    }
    for ((_, (ox, oy), head, ..), members) in bundles {
        if members.len() < 2 {
            continue;
        }
        let out = (f32::from(ox), f32::from(oy));
        let starts: Vec<Point> = members.iter().map(|&member| routes[member][0]).collect();
        let mean = |of: fn(&Point) -> f32| (starts.iter().map(of).sum::<f32>() / starts.len() as f32).round();
        let tip = if ox == 0 { Point::new(mean(|p| p.x), starts[0].y) } else { Point::new(starts[0].x, mean(|p| p.y)) };
        let long = if head == Head::Triangle { 11.0 } else { 14.0 };
        let base = Point::new(tip.x + out.0 * long, tip.y + out.1 * long);
        let branched: Option<Vec<Vec<Point>>> =
            members.iter().map(|&member| branch(&routes[member], base, out, long + 12.0)).collect();
        let Some(branched) = branched else { continue };
        for (place, (member, points)) in members.into_iter().zip(branched).enumerate() {
            routes[member] = points;
            shared[member] = if place == 0 { Share::Lead(tip) } else { Share::Follow };
        }
        heads.push((head, tip, Point::new(tip.x + out.0 * 20.0, tip.y + out.1 * 20.0)));
    }
    (shared, heads)
}

/// The line through `points` led from `base` instead of from its own start: it leaves `base`
/// going `out` and joins the line where that runs `out` again after its first bend (or, where it
/// never bends, where it ends), in one smooth bend of its own. `None` where the line never gets
/// `reach` out from its start.
fn branch(points: &[Point], base: Point, out: (f32, f32), reach: f32) -> Option<Vec<Point>> {
    let side = *points.first()?;
    let beyond = |point: Point| (point.x - side.x) * out.0 + (point.y - side.y) * out.1;
    // How much a stretch runs `out`: 1 for wholly.
    let along = |a: Point, b: Point| {
        let length = a.distance(b);
        if length < 0.01 { 1.0 } else { ((b.x - a.x) * out.0 + (b.y - a.y) * out.1) / length }
    };
    let mut bent = false;
    let mut joins = points.len() - 1;
    for index in 1..points.len() {
        let way = along(points[index - 1], points[index]);
        bent |= way < 0.98;
        if bent && way > 0.999 && beyond(points[index - 1]) >= reach {
            joins = index - 1;
            break;
        }
    }
    let join = points[joins];
    if beyond(join) < reach {
        return None;
    }
    let half = (beyond(join) - beyond(base)) * 0.5;
    let mut led = Scene::curve(&[
        base,
        Point::new(base.x + out.0 * half, base.y + out.1 * half),
        Point::new(join.x - out.0 * half, join.y - out.1 * half),
        join,
    ]);
    led.extend_from_slice(&points[joins + 1..]);
    Some(led)
}

/// Where a cardinality stands beside an end of the line through `points` (its last end, or its
/// first): just off the box the line meets and to one side of the line, the side it does not
/// bend to where that is free, else wherever crosses the fewest `lines` and `taken` boxes.
fn count(
    measure: &dyn Measure,
    points: &[Point],
    last: bool,
    words: &str,
    lines: &[&[Point]],
    taken: &[Rect],
) -> Option<Rect> {
    if words.is_empty() {
        return None;
    }
    let walk: Vec<Point> = if last { points.iter().rev().copied().collect() } else { points.to_vec() };
    let &tip = walk.first()?;
    let next = walk.iter().find(|point| point.distance(tip) > 4.0)?;
    let length = next.distance(tip);
    let (ax, ay) = ((next.x - tip.x) / length, (next.y - tip.y) / length);
    // Across the line, toward the side it bends away from; right of an upright line and over a
    // level one where it runs straight.
    let (mut sx, mut sy) = (-ay, ax);
    let later = walk.iter().find(|point| point.distance(tip) > 36.0).or(walk.last()).copied().unwrap_or(tip);
    let bends = (later.x - tip.x) * sx + (later.y - tip.y) * sy;
    let upright = ay.abs() > ax.abs();
    let straight_side = if upright { sx > 0.0 } else { sy < 0.0 };
    if bends > 1.0 || (bends.abs() <= 1.0 && !straight_side) {
        (sx, sy) = (-sx, -sy);
    }
    let (w, h) = measure.text(words, Font::SMALL, None);
    let (along, across) = if upright { (h, w) } else { (w, h) };
    let place = |side: f32, further: f32| {
        let reach = COUNT_GAP.1 + further + along * 0.5;
        let aside = COUNT_GAP.0 + across * 0.5;
        let at = Point::new(tip.x + ax * reach + side * sx * aside, tip.y + ay * reach + side * sy * aside);
        Rect::around(Point::new(at.x.round(), at.y.round()), (w, h))
    };
    let crowded = |rect: Rect| {
        let near = rect.grown(2.0);
        let crossed =
            lines.iter().filter(|line| line.windows(2).any(|pair| look::crosses(pair[0], pair[1], near))).count();
        crossed + taken.iter().filter(|other| other.overlaps(near)).count()
    };
    let tries = [0.0, 10.0, 20.0, 30.0, 40.0].into_iter().flat_map(|further| [(1.0, further), (-1.0, further)]);
    let mut best: Option<(usize, Rect)> = None;
    for (side, further) in tries {
        let rect = place(side, further);
        let crowd = crowded(rect);
        if crowd == 0 {
            return Some(rect);
        }
        if best.is_none_or(|(least, _)| crowd < least) {
            best = Some((crowd, rect));
        }
    }
    best.map(|(_, rect)| rect)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Item, Roughly};

    fn read_text(text: &str) -> (ClassChart, Vec<crate::Problem>) {
        let (_, _, mut source) = crate::read(text).expect("a class diagram");
        let chart = read(&mut source);
        (chart, source.problems)
    }

    fn class<'a>(chart: &'a ClassChart, id: &str) -> &'a ClassDef {
        chart.classes.iter().find(|class| class.id == id).unwrap_or_else(|| panic!("no class {id}"))
    }

    fn texts(scene: &Scene) -> Vec<&str> {
        scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn namespaces_take_a_label_and_nest_by_their_dots() {
        let (chart, problems) = read_text(
            "classDiagram\n namespace Auth[\"Authentication Service\"] {\n  class UserService\n }\n \
             namespace Company.Engineering.Backend {\n  class Developer\n }\n namespace Company.Engineering {\n  class Lead\n }\n \
             namespace Auth {\n  class Token\n }",
        );
        assert_eq!(problems, []);
        let shown: Vec<(&str, Option<&str>)> = chart
            .namespaces
            .iter()
            .map(|space| (space.name.as_str(), space.parent.map(|parent| chart.namespaces[parent].name.as_str())))
            .collect();
        assert_eq!(
            shown,
            [
                ("Authentication Service", None),
                ("Company", None),
                ("Engineering", Some("Company")),
                ("Backend", Some("Engineering"))
            ]
        );
        let group = |id: &str| class(&chart, id).group.map(|group| chart.namespaces[group].name.as_str());
        assert_eq!(
            (group("UserService"), group("Developer"), group("Lead"), group("Token")),
            (Some("Authentication Service"), Some("Backend"), Some("Engineering"), Some("Authentication Service"))
        );
    }

    #[test]
    fn classes_and_their_members_are_read() {
        let (chart, problems) = read_text(
            "classDiagram\n class Animal {\n  <<abstract>>\n  +String name\n  -int age$\n  +List~Food~ diet\n  +eat(Food food) bool\n  \
             +move()*\n  #sleep(int hours)$ void\n }\n Animal : +breathe()\n Animal : ~Map~String, List~int~~ memo\n \
             class Box~T~\n class Shape[\"A shape\"]:::round\n <<interface>> Drawable\n class Plain <<service>>\n class `Odd name`\n Lonely",
        );
        assert_eq!(problems, []);
        let animal = class(&chart, "Animal");
        assert_eq!(animal.annotation.as_deref(), Some("«abstract»"));
        assert_eq!(animal.attributes, ["+String name", "-int age", "+List<Food> diet", "~Map<String, List<int>> memo"]);
        assert_eq!(animal.methods, ["+eat(Food food): bool", "+move()", "#sleep(int hours): void", "+breathe()"]);
        assert_eq!(class(&chart, "Box").name, "Box<T>");
        assert_eq!(
            (class(&chart, "Shape").name.as_str(), class(&chart, "Shape").classes.as_slice()),
            ("A shape", &["round".to_owned()][..])
        );
        assert_eq!(class(&chart, "Drawable").annotation.as_deref(), Some("«interface»"));
        assert_eq!(class(&chart, "Plain").annotation.as_deref(), Some("«service»"));
        assert!(chart.classes.iter().any(|class| class.id == "Odd name"));
        assert!(chart.classes.iter().any(|class| class.id == "Lonely"));
    }

    #[test]
    fn every_relation_is_read_with_its_ends_and_turned_parent_first() {
        let relation = |text: &str| {
            let (chart, problems) = read_text(&format!("classDiagram\n {text}"));
            assert_eq!((problems, chart.relations.len()), (Vec::new(), 1), "{text}");
            let relation = chart.relations[0].clone();
            let names = (chart.classes[relation.from].id.clone(), chart.classes[relation.to].id.clone());
            (names, relation.heads, relation.dashed)
        };
        let named = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(relation("Animal <|-- Duck"), (named("Animal", "Duck"), (Head::Triangle, Head::None), false));
        assert_eq!(relation("Duck --|> Animal"), (named("Animal", "Duck"), (Head::Triangle, Head::None), false));
        assert_eq!(relation("Car *-- Wheel"), (named("Car", "Wheel"), (Head::Diamond(true), Head::None), false));
        assert_eq!(relation("Wheel --* Car"), (named("Car", "Wheel"), (Head::Diamond(true), Head::None), false));
        assert_eq!(relation("Pond o-- Duck"), (named("Pond", "Duck"), (Head::Diamond(false), Head::None), false));
        assert_eq!(relation("A --> B"), (named("A", "B"), (Head::None, Head::Open), false));
        assert_eq!(relation("A <-- B"), (named("B", "A"), (Head::None, Head::Open), false));
        assert_eq!(relation("A -- B"), (named("A", "B"), (Head::None, Head::None), false));
        assert_eq!(relation("A ..> B"), (named("A", "B"), (Head::None, Head::Open), true));
        assert_eq!(relation("A ..|> B"), (named("B", "A"), (Head::Triangle, Head::None), true));
        assert_eq!(relation("A .. B"), (named("A", "B"), (Head::None, Head::None), true));
        assert_eq!(relation("A <|--|> B"), (named("A", "B"), (Head::Triangle, Head::Triangle), false));
        assert_eq!(relation("A <--> B"), (named("A", "B"), (Head::Open, Head::Open), false));
        assert_eq!(relation("A ()-- B"), (named("B", "A"), (Head::None, Head::Ring), false));
        assert_eq!(relation("Zoo--Bear"), (named("Zoo", "Bear"), (Head::None, Head::None), false));
        // Cardinalities and words, which may hold what a line is made of.
        let (chart, problems) =
            read_text("classDiagram\n Customer \"1\" --> \"0..*\" Order : places\n Order \"1..*\" --* \"1\" Shop");
        assert_eq!(problems, []);
        let first = &chart.relations[0];
        assert_eq!((first.counts.0.as_str(), first.counts.1.as_str(), first.text.as_str()), ("1", "0..*", "places"));
        let second = &chart.relations[1];
        assert_eq!(
            (chart.classes[second.from].id.as_str(), second.counts.0.as_str(), second.counts.1.as_str()),
            ("Shop", "1", "1..*")
        );
    }

    #[test]
    fn namespaces_notes_and_styles_are_read() {
        let (chart, problems) = read_text(
            "classDiagram\n direction LR\n namespace Shapes {\n  class Circle\n  class Square {\n   +side int\n  }\n }\n \
             Circle <|-- Ring\n note for Circle \"round\"\n note \"About it all\"\n classDef warm fill:#fde68a\n \
             cssClass \"Circle,Square\" warm\n style Ring stroke:#f00\n link Circle \"https://x\"\n click Square call x()",
        );
        assert_eq!(problems, []);
        assert_eq!(chart.direction, Direction::Right);
        assert_eq!(chart.namespaces[0].name, "Shapes");
        assert_eq!((class(&chart, "Circle").group, class(&chart, "Ring").group), (Some(0), None));
        assert_eq!(class(&chart, "Circle").note, "round");
        assert_eq!(chart.notes, ["About it all"]);
        assert_eq!(class(&chart, "Square").styling.fill, Some(Paint::Rgb(253, 230, 138)));
        assert_eq!(class(&chart, "Ring").styling.stroke, Some(Paint::Rgb(255, 0, 0)));
        let scene = chart.layout(&Roughly, 800.0);
        for words in ["Shapes", "round", "About it all", "+side int"] {
            assert!(texts(&scene).contains(&words), "{words}");
        }
    }

    #[test]
    fn what_makes_no_sense_is_said_and_the_rest_is_drawn() {
        let (chart, problems) = read_text(
            "classDiagram\n A <|-- B\n }\n namespace {\n class\n class C~T\n class D[\"never closed\"\n note for\n note words\n \
             two words\n \"1\" --> B\n direction up\n class E <<>>\n F --> G",
        );
        let lines: Vec<usize> = problems.iter().map(|problem| problem.line).collect();
        assert_eq!(lines, [3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13], "{problems:?}");
        assert_eq!(chart.relations.len(), 2);
        assert!(chart.layout(&Roughly, 800.0).items.len() > 6);
    }

    #[test]
    fn hostile_text_never_breaks_it() {
        let many = (0..3000).fold(String::new(), |text, n| text + &format!(" C{n} <|-- C{}\n", n + 1));
        let (large, problems) = read_text(&format!("classDiagram\n{many}"));
        assert!(large.classes.len() <= MOST && !problems.is_empty());
        assert!(large.layout(&Roughly, 800.0).width.is_finite());
        let members = format!("classDiagram\n class Big {{\n{} }}", "  +field int\n".repeat(500));
        let (big, problems) = read_text(&members);
        assert!(big.classes[0].attributes.len() <= MEMBERS && !problems.is_empty());
        let nested = format!("classDiagram\n{} A --> B\n", " namespace N {\n".repeat(100));
        assert!(read_text(&nested).0.layout(&Roughly, 800.0).width.is_finite());
        for odd in [
            "--",
            "-->",
            "A --",
            "--> B",
            "A \"1\" -->",
            "\"\" -- \"\"",
            "A ~~~ B",
            "A~~~~",
            "class A~",
            "class [x]",
            "é <|-- ü : ✓",
            "A --> A",
            "A : ",
            "A : )(",
            "<<>>",
            "<<x",
            "note for A",
            "class A {\n",
            "A \"x --> B",
        ] {
            let (chart, _) = read_text(&format!("classDiagram\n {odd}"));
            let scene = chart.layout(&Roughly, 800.0);
            assert!(scene.width.is_finite() && scene.height.is_finite(), "{odd}");
        }
        assert_eq!(generic("~a~ b~~ c~"), "~a~ b~~ c~", "what closes nothing stays");
    }

    #[test]
    fn a_class_diagram_is_drawn_with_everything_in_its_place() {
        let diagram = crate::parse(
            "classDiagram\n class Animal {\n  <<abstract>>\n  +name String\n  +speak() String\n }\n Animal <|-- Dog\n Animal <|-- Cat\n \
             Owner \"1\" --> \"*\" Animal : owns\n note for Dog \"barks\"",
        )
        .expect("a diagram");
        assert_eq!(diagram.problems, []);
        let scene = diagram.layout(&Roughly, 800.0);
        let all = Rect::new(0.0, 0.0, scene.width, scene.height);
        assert!(all.holds(scene.bounds(&Roughly).expect("something drawn"), 0.01));
        let boxes: Vec<Rect> = scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Rect { rect, fill: Paint::Role(Role::Node | Role::Group), .. } => Some(*rect),
                _ => None,
            })
            .collect();
        assert_eq!(boxes.len(), 5, "{boxes:?}");
        for (index, one) in boxes.iter().enumerate() {
            assert!((one.x - boxes[0].x).fract() == 0.0 && (one.y - boxes[0].y).fract() == 0.0, "{one:?}");
            for other in &boxes[index + 1..] {
                assert!(!one.overlaps(*other), "{one:?} {other:?}");
            }
        }
        // The parent stands over its children, and every word is drawn.
        let top = |words: &str| {
            scene.items.iter().find_map(|item| match item {
                Item::Text { text, at, .. } if text == words => Some(at.y),
                _ => None,
            })
        };
        assert!(top("Animal") < top("Dog") && top("Animal") < top("Cat"));
        for words in ["«abstract»", "+name String", "+speak(): String", "owns", "1", "*", "barks"] {
            assert!(texts(&scene).contains(&words), "{words}");
        }
        // A cardinality lies clear of every box.
        for words in ["1", "*"] {
            let item = scene.items.iter().find(|item| matches!(item, Item::Text { text, .. } if text == words));
            let Some(Item::Text { at, .. }) = item else { panic!("{words}") };
            let (w, h) = Roughly.text(words, Font::SMALL, None);
            let rect = Rect::around(*at, (w, h));
            assert!(boxes.iter().all(|other| !other.overlaps(rect)), "{words} {rect:?}");
        }
    }
}
