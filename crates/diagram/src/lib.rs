//! Diagrams from text. [`parse`] reads a diagram written in Mermaid's syntax, which every model
//! knows how to write, and [`Diagram::layout`] lays it out as a [`Scene`]: boxes, lines and words
//! in logical pixels, painted with roles in place of colours. Whoever draws the scene (the app's
//! renderer, or anything else) needs to know nothing of diagrams, and this crate nothing of
//! drawing: it has no dependencies and does no I/O.
//!
//! How it is put together, for whoever adds to it:
//!
//! * [`scene`] is what everything is drawn from, and the only thing a renderer reads.
//! * [`graph`] lays out nodes and lines in layers; every diagram of boxes joined by lines
//!   (flowcharts, states, classes, entities) asks it where things go.
//! * [`look`] is what the diagrams share so that they look alike: strokes, paddings, a node's
//!   box, the words on a line.
//! * [`text`] reads what the diagrams share in their syntax: labels, colours, styles.
//! * Each kind of diagram is one module with a `parse` that reads its lines and gives back a
//!   [`Chart`], which lays itself out. A new kind is a new module, a line in [`Kind`] and one in
//!   [`parse`].
//!
//! Reading is forgiving: a line that makes no sense is left out and said in
//! [`Diagram::problems`], and the rest is drawn. Nothing here panics on what it is given, and
//! what it reads is capped ([`MOST`], [`LINES`]).

pub mod graph;
pub mod look;
mod note;
mod rows;
pub mod scene;
pub mod text;

mod class;
mod entity;
mod flowchart;
mod gantt;
mod gitgraph;
mod journey;
mod mindmap;
mod pie;
mod quadrant;
mod sequence;
mod state;
mod timeline;
mod xychart;

pub use scene::{Align, Dash, Font, Item, Measure, Paint, Point, Rect, Role, Roughly, Scene, Stroke};

/// The most text read as one diagram, in bytes: more is not a diagram anyone reads.
pub const MOST: usize = 256 * 1024;
/// The most lines read of one diagram.
pub const LINES: usize = 4000;
/// Room left around a diagram.
const MARGIN: f32 = 16.0;

/// A kind of diagram.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Boxes joined by arrows (`flowchart`, `graph`).
    Flowchart,
    /// Messages between participants over time (`sequenceDiagram`).
    Sequence,
    /// States and what leads from one to the next (`stateDiagram`).
    State,
    /// Classes with their members and how they relate (`classDiagram`).
    Class,
    /// Entities with their attributes and how they relate (`erDiagram`).
    Entity,
    /// Parts of a whole (`pie`).
    Pie,
    /// Tasks over time (`gantt`).
    Gantt,
    /// Ideas branching from one (`mindmap`).
    Mindmap,
    /// Events in order (`timeline`).
    Timeline,
    /// Bars and lines over two axes (`xychart`).
    XyChart,
    /// Points in four quadrants (`quadrantChart`).
    Quadrant,
    /// Commits, branches and merges (`gitGraph`).
    GitGraph,
    /// The steps of a journey and how each felt (`journey`).
    Journey,
}

impl Kind {
    /// The kind the first word of a diagram names, if it is one drawn here.
    #[must_use]
    pub fn named(word: &str) -> Option<Self> {
        Some(match word.trim_end_matches("-beta").trim_end_matches("-v2") {
            "flowchart" | "graph" | "flowchart-elk" => Self::Flowchart,
            "sequenceDiagram" => Self::Sequence,
            "stateDiagram" => Self::State,
            "classDiagram" => Self::Class,
            "erDiagram" => Self::Entity,
            "pie" => Self::Pie,
            "gantt" => Self::Gantt,
            "mindmap" => Self::Mindmap,
            "timeline" => Self::Timeline,
            "xychart" => Self::XyChart,
            "quadrantChart" => Self::Quadrant,
            "gitGraph" => Self::GitGraph,
            "journey" => Self::Journey,
            _ => return None,
        })
    }

    /// What it is called, for a person.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Flowchart => "Flowchart",
            Self::Sequence => "Sequence",
            Self::State => "States",
            Self::Class => "Classes",
            Self::Entity => "Entities",
            Self::Pie => "Pie chart",
            Self::Gantt => "Gantt chart",
            Self::Mindmap => "Mind map",
            Self::Timeline => "Timeline",
            Self::XyChart => "Chart",
            Self::Quadrant => "Quadrants",
            Self::GitGraph => "Git graph",
            Self::Journey => "Journey",
        }
    }
}

/// Something in a diagram's text that was not understood and so was left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The line it is on, counted from 1.
    pub line: usize,
    /// What is wrong with it, in a few words.
    pub text: String,
}

/// A diagram that was read and lays itself out.
pub trait Chart: std::fmt::Debug {
    /// Lays it out, measuring its words with `measure`. `width` is the room there is across,
    /// for what fills it (a chart over time); what has a size of its own ignores it.
    fn layout(&self, measure: &dyn Measure, width: f32) -> Scene;
}

/// A line of a diagram's text, as a kind of diagram reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line<'a> {
    /// Its number in the text, counted from 1.
    pub number: usize,
    /// How far it is set in: spaces, a tab counting as four.
    pub indent: usize,
    /// What it says, without what is around it and without a comment after it. Never empty.
    pub text: &'a str,
}

/// The text of a diagram, ready for its kind to read: the lines after the one that names the
/// kind, without comments, directives and empty lines.
#[derive(Debug)]
pub struct Source<'a> {
    /// The number of the line that names the kind, counted from 1.
    pub number: usize,
    /// What stands after the kind on the first line (`TD` of `flowchart TD`).
    pub header: &'a str,
    /// The lines to read.
    pub lines: Vec<Line<'a>>,
    problems: Vec<Problem>,
}

impl Source<'_> {
    /// Notes that `line` was not understood: it is left out, and the reader is told why.
    pub fn problem(&mut self, line: usize, text: impl Into<String>) {
        // What a hostile text can make of these is capped like the text itself.
        if self.problems.len() < 50 {
            self.problems.push(Problem { line, text: text.into() });
        }
    }
}

/// A diagram, read.
#[derive(Debug)]
pub struct Diagram {
    /// Its kind.
    pub kind: Kind,
    /// Its title, from the front matter or a `title` line; empty for none.
    pub title: String,
    /// What was not understood and left out.
    pub problems: Vec<Problem>,
    chart: Box<dyn Chart>,
}

impl Diagram {
    /// Lays the diagram out for `width` logical pixels across, under its title if it has one,
    /// with room around it. An empty scene (no size) when there is nothing to draw.
    #[must_use]
    pub fn layout(&self, measure: &dyn Measure, width: f32) -> Scene {
        let width = if width.is_finite() { width.clamp(240.0, 4000.0) } else { 720.0 };
        let mut scene = self.chart.layout(measure, width - 2.0 * MARGIN);
        if scene.items.is_empty() {
            return Scene::default();
        }
        if !self.title.is_empty() {
            scene.fit(measure, 0.0);
            let wrap = Some(scene.width.max(width - 2.0 * MARGIN));
            let (_, tall) = measure.text(&self.title, Font::TITLE, wrap);
            scene.shift(0.0, tall + 12.0);
            let at = Point::new(scene.width.max(1.0) * 0.5, 0.0);
            scene.text_at(at, (Align::Middle, Align::Start), self.title.clone(), Font::TITLE, Role::Ink, wrap);
        }
        scene.fit(measure, MARGIN);
        scene
    }
}

/// Reads a diagram. `None` when the text names no kind of diagram that is drawn here (it is
/// then shown as the text it is), or is longer than [`MOST`].
#[must_use]
pub fn parse(text: &str) -> Option<Diagram> {
    let (kind, mut title, mut source) = read(text)?;
    let chart: Box<dyn Chart> = match kind {
        Kind::Flowchart => flowchart::parse(&mut source),
        Kind::Sequence => sequence::parse(&mut source, &mut title),
        Kind::State => state::parse(&mut source),
        Kind::Class => class::parse(&mut source),
        Kind::Entity => entity::parse(&mut source),
        Kind::Pie => pie::parse(&mut source, &mut title),
        Kind::Gantt => gantt::parse(&mut source, &mut title),
        Kind::Mindmap => mindmap::parse(&mut source),
        Kind::Timeline => timeline::parse(&mut source, &mut title),
        Kind::XyChart => xychart::parse(&mut source, &mut title),
        Kind::Quadrant => quadrant::parse(&mut source, &mut title),
        Kind::GitGraph => gitgraph::parse(&mut source),
        Kind::Journey => journey::parse(&mut source, &mut title),
    };
    Some(Diagram { kind, title, problems: source.problems, chart })
}

/// What a kind's reader is handed: the kind the text names, the title its front matter gives and
/// the lines that say something.
fn read(text: &str) -> Option<(Kind, String, Source<'_>)> {
    if text.len() > MOST {
        return None;
    }
    let mut title = String::new();
    let mut lines = Vec::new();
    let mut matter = None;
    // Inside `accDescr { … }`, a description for readers, or a directive `%%{ … }%%`, over as many lines as
    // it takes: what ends it.
    let mut until = None;
    for (index, raw) in text.lines().enumerate().take(LINES) {
        let trimmed = raw.trim();
        if let Some(end) = until {
            until = Some(end).filter(|end| !trimmed.contains(end));
            continue;
        }
        if trimmed.starts_with("%%{") && !trimmed.contains("}%%") {
            until = Some("}%%");
            continue;
        }
        // The front matter: lines between two `---` at the very top; only its title is read.
        if matter.is_none() && lines.is_empty() && trimmed == "---" {
            matter = Some(true);
            continue;
        }
        if matter == Some(true) {
            if trimmed == "---" {
                matter = Some(false);
            } else if let Some(given) = trimmed.strip_prefix("title:") {
                title = text::label(given);
            }
            continue;
        }
        let said = uncommented(trimmed);
        if said.is_empty() || said.starts_with("accTitle") || said.starts_with("accDescr") {
            let open = said.starts_with("accDescr") && said.contains('{') && !said.contains('}');
            until = open.then_some("}");
            continue;
        }
        let indent = raw.chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 4 } else { 1 }).sum();
        lines.push(Line { number: index + 1, indent, text: said });
    }
    let first = *lines.first()?;
    let (word, header) = first.text.split_once(char::is_whitespace).unwrap_or((first.text, ""));
    // `stateDiagram-v2`, `pie title Pets`, `pie showData`.
    let kind = Kind::named(word.trim_end_matches(':'))?;
    let header = header.trim();
    Some((kind, title, Source { number: first.number, header, lines: lines.split_off(1), problems: Vec::new() }))
}

/// A line without the comment that ends it (`%% …`) and without a directive (`%%{ … }%%`).
fn uncommented(line: &str) -> &str {
    if line.starts_with("%%") {
        return "";
    }
    // A comment starts after a blank: `%%` inside a word or inside the quotes of a label is not one.
    let mut quoted = false;
    for (at, byte) in line.bytes().enumerate() {
        match byte {
            b'"' => quoted = !quoted,
            b' ' | b'\t' if !quoted && line.as_bytes()[at + 1..].starts_with(b"%%") => return line[..at].trim_end(),
            _ => {}
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_word_says_what_kind_of_diagram_it_is() {
        let kind = |text: &str| parse(text).map(|diagram| diagram.kind);
        assert_eq!(kind("flowchart TD\n A --> B"), Some(Kind::Flowchart));
        assert_eq!(kind("%% a comment first\n\n  graph LR\n A --> B"), Some(Kind::Flowchart));
        assert_eq!(kind("stateDiagram-v2\n [*] --> A"), Some(Kind::State));
        assert_eq!(kind("xychart-beta\n bar [1, 2]"), Some(Kind::XyChart));
        assert_eq!(kind("pie title Pets\n \"Dogs\" : 3"), Some(Kind::Pie));
        assert_eq!(kind("sequenceDiagram"), Some(Kind::Sequence));
        // What is drawn elsewhere, or nowhere, stays the text it is.
        for text in ["", "   \n\n", "sankey-beta\n a,b,1", "let x = 1;", "%% only a comment", "flowcharts TD"] {
            assert_eq!(kind(text), None, "{text:?}");
        }
        assert_eq!(kind(&format!("flowchart TD\n{}", "A --> B\n".repeat(MOST / 8 + 1))), None, "too long to be one");
    }

    #[test]
    fn comments_directives_and_front_matter_are_not_the_diagram() {
        let text = "---\ntitle: \"How a request moves\"\nconfig:\n  theme: dark\n---\n%%{init: {'theme':'base'}}%%\n\
                    flowchart LR %% left to right\n  accTitle: A title for readers\n\n  A --> B %% the only line\n\tB --> C\n";
        let (kind, title, source) = read(text).unwrap();
        assert_eq!((kind, title.as_str(), source.header), (Kind::Flowchart, "How a request moves", "LR"));
        // The lines that say something, numbered as in the text.
        assert_eq!(
            source.lines.iter().map(|line| (line.number, line.indent, line.text)).collect::<Vec<_>>(),
            [(10, 2, "A --> B"), (11, 4, "B --> C")]
        );
        assert_eq!(uncommented("A[\"100%% sure\"] --> B"), "A[\"100%% sure\"] --> B", "no comment inside a label");
        assert_eq!(
            uncommented("A[\"50 %% done\"] --> B %% half"),
            "A[\"50 %% done\"] --> B",
            "nor after a blank in one"
        );
        assert_eq!(uncommented("A[\"never closed] --> B %% é"), "A[\"never closed] --> B %% é");
        assert_eq!(uncommented("é\t%% said"), "é");
    }

    #[test]
    fn a_long_title_is_drawn_in_the_lines_it_was_measured_in() {
        let text = format!("pie title {}\n \"One\" : 1", "What came of it all ".repeat(12));
        let scene = parse(&text).unwrap().layout(&Roughly, 400.0);
        assert!(scene.width < 402.0, "{}", scene.width);
        scene.assert_words_apart(0.0);
    }

    #[test]
    fn a_directive_over_several_lines_is_not_the_diagram() {
        let text = "%%{init: {\n  'theme': 'base',\n  'flowchart': {'curve': 'linear'}\n}}%%\nflowchart LR\n  A --> B";
        let (kind, _, source) = read(text).unwrap();
        assert_eq!((kind, source.number, source.lines.len()), (Kind::Flowchart, 5, 1));
    }

    #[test]
    fn a_description_for_readers_over_several_lines_is_not_the_diagram() {
        let text = "flowchart LR\n  accTitle: Decisions\n  accDescr {\n    Bob's process\n    for deciding\n  }\n  A --> B\n  accDescr { on one line }\n  B --> C";
        let (_, _, source) = read(text).unwrap();
        let said: Vec<(usize, &str)> = source.lines.iter().map(|line| (line.number, line.text)).collect();
        assert_eq!(said, [(7, "A --> B"), (9, "B --> C")]);
    }

    #[test]
    fn a_title_stands_over_the_diagram_and_nothing_is_no_diagram() {
        let plain = parse("flowchart TD\n A[Start] --> B[End]").unwrap().layout(&Roughly, 720.0);
        let titled =
            parse("---\ntitle: The way\n---\nflowchart TD\n A[Start] --> B[End]").unwrap().layout(&Roughly, 720.0);
        assert!(plain.width > 0.0 && titled.height > plain.height + 10.0, "{} {}", plain.height, titled.height);
        assert!(
            titled
                .items
                .iter()
                .any(|item| matches!(item, Item::Text { text, font, .. } if text == "The way" && *font == Font::TITLE))
        );
        // Everything lies inside the scene, with room around it.
        let bounds = titled.bounds(&Roughly).unwrap();
        assert!(
            bounds.x >= MARGIN - 0.01 && bounds.right() <= titled.width - MARGIN + 1.01,
            "{bounds:?} in {}",
            titled.width
        );
        let nothing = parse("flowchart TD").unwrap().layout(&Roughly, f32::NAN);
        assert_eq!((nothing.items.len(), nothing.width, nothing.height), (0, 0.0, 0.0));
    }
}
