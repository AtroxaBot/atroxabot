//! Entity relationship diagrams (`erDiagram`): entities drawn as tables of their attributes,
//! joined by lines whose ends say how many of each there are (crow's feet).
//!
//! What is read: entities by name, quoted, or with an alias (`p[Person]`), with or without a
//! block of attributes (`type name PK, FK "comment"`, on lines of their own or on one line);
//! relationships `A ||--o{ B : label`, their ends written as marks (`|o`, `||`, `}o`, `}|` and
//! the mirrored `o|`, `o{`, `|{`) or in words (`zero or one`, `only one`, `one or more`,
//! `many(0)`, `1+`, …), `--` or `to` for identifying (solid) and `..` or `optionally to` for
//! not (dashed); `direction`; `subgraph … end`; `classDef`, `class`, `style` and `:::`.

use std::collections::{BTreeMap, HashMap};

use crate::graph::{Direction, Edge, End, Graph, Group, Node};
use crate::look;
use crate::scene::{Align, Dash, Font, Head, Measure, Paint, Point, Rect, Role, Scene, Stroke};
use crate::text::{self, Styling};
use crate::{Chart, Source};

/// The most entities and relationships drawn: a larger diagram is cut off, and says so.
const MOST: usize = 400;
/// The most attributes of one entity.
const MOST_ROWS: usize = 120;
/// Room between a table's words and its outline, across.
const SIDE_PAD: f32 = 14.0;
/// Room over and under the name in a table's header.
const HEAD_PAD: f32 = 9.0;
/// Room over and under the words of a row.
const ROW_PAD: f32 = 4.0;
/// Room over the first row and under the last, beside the rows' own.
const BODY_PAD: f32 = 5.0;
/// Between two columns of a table.
const COLUMN_GAP: f32 = 14.0;
/// The width a comment is wrapped at.
const COMMENT_WRAP: f32 = 180.0;
/// Room kept along the flow on both sides of a relationship's words, for the crow's feet.
const LABEL_CLEAR: f32 = 16.0;
/// The least room between the ends of two lines on one side of a table: two feet side by side.
const FOOT_GAP: f32 = 24.0;
/// How far from a table's corners the lines' ends stay.
const FOOT_INSET: f32 = 14.0;
/// How far a line runs straight out of its table, for its crow's foot to stand on.
const FOOT_STRAIGHT: f32 = 22.0;
/// The least room along the flow for a line to bend in after its foot.
const FOOT_BEND: f32 = 16.0;
/// No table is narrower than this.
const NARROWEST: f32 = 120.0;

/// How many of an entity stand at one end of a relationship.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Many {
    ZeroOrOne,
    One,
    ZeroOrMore,
    OneOrMore,
}

impl Many {
    /// What a mark of two characters says: `|o`, `||`, `}o`, `}|` and their mirrors.
    fn marked(mark: &str) -> Option<Self> {
        let chars: Vec<char> = mark.chars().collect();
        let [a, b] = chars[..] else { return None };
        if !chars.iter().all(|c| matches!(c, '|' | 'o' | '{' | '}')) {
            return None;
        }
        let many = a == '{' || a == '}' || b == '{' || b == '}';
        let zero = a == 'o' || b == 'o';
        let braces = chars.iter().filter(|c| matches!(c, '{' | '}')).count();
        if braces > 1 || (zero && a == b) {
            return None;
        }
        Some(match (zero, many) {
            (true, true) => Self::ZeroOrMore,
            (false, true) => Self::OneOrMore,
            (true, false) => Self::ZeroOrOne,
            (false, false) => Self::One,
        })
    }

    /// What the words for it say: `zero or one`, `only one`, `many(0)`, `1+`, ….
    fn worded(words: &str) -> Option<Self> {
        Some(match words.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase().as_str() {
            "one or zero" | "zero or one" => Self::ZeroOrOne,
            "only one" | "1" | "exactly one" => Self::One,
            "zero or more" | "zero or many" | "many(0)" | "0+" => Self::ZeroOrMore,
            "one or more" | "one or many" | "many(1)" | "1+" => Self::OneOrMore,
            _ => return None,
        })
    }

    /// The crow's foot drawn for it.
    fn head(self) -> Head {
        match self {
            Self::ZeroOrOne => Head::ZeroOrOne,
            Self::One => Head::One,
            Self::ZeroOrMore => Head::ZeroOrMany,
            Self::OneOrMore => Head::OneOrMany,
        }
    }
}

/// What an attribute is a key of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    Primary,
    Foreign,
    Unique,
}

impl Key {
    fn named(word: &str) -> Option<Self> {
        Some(match word {
            "PK" => Self::Primary,
            "FK" => Self::Foreign,
            "UK" => Self::Unique,
            _ => return None,
        })
    }

    fn word(self) -> &'static str {
        match self {
            Self::Primary => "PK",
            Self::Foreign => "FK",
            Self::Unique => "UK",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Attribute {
    kind: String,
    name: String,
    keys: Vec<Key>,
    comment: String,
}

impl Attribute {
    /// Its keys as they are shown: `PK, FK`.
    fn keys(&self) -> String {
        self.keys.iter().map(|key| key.word()).collect::<Vec<_>>().join(", ")
    }
}

#[derive(Debug, Clone, PartialEq)]
struct EntityDef {
    id: String,
    text: String,
    attributes: Vec<Attribute>,
    group: Option<usize>,
    classes: Vec<String>,
    styling: Styling,
}

#[derive(Debug, Clone, PartialEq)]
struct GroupDef {
    id: String,
    title: String,
    parent: Option<usize>,
    direction: Option<Direction>,
}

#[derive(Debug, Clone, PartialEq)]
struct Relation {
    from: usize,
    to: usize,
    /// How many stand at its start and at its end.
    ends: (Many, Many),
    /// Solid when the one at its end needs the one at its start to be told apart.
    identifying: bool,
    text: String,
}

/// An entity relationship diagram, read.
#[derive(Debug, Default)]
struct Entities {
    direction: Direction,
    tables: Vec<EntityDef>,
    groups: Vec<GroupDef>,
    relations: Vec<Relation>,
}

/// Reads an entity relationship diagram.
pub(crate) fn parse(source: &mut Source) -> Box<dyn Chart> {
    Box::new(read(source))
}

/// Reads an entity relationship diagram, as itself.
fn read(source: &mut Source) -> Entities {
    let mut chart = Entities { direction: Direction::named(source.header).unwrap_or_default(), ..Entities::default() };
    let mut reader = Reader::default();
    let lines = std::mem::take(&mut source.lines);
    for line in &lines {
        if let Err(problem) = reader.line(line.text, &mut chart) {
            source.problem(line.number, problem);
        }
    }
    let last = lines.last().map_or(1, |line| line.number);
    if reader.open.is_some() {
        source.problem(last, "an entity's attributes are never closed with }");
    }
    if chart.tables.len() >= MOST || chart.relations.len() >= MOST {
        source.problem(last, format!("only the first {MOST} entities and relationships are drawn"));
    }
    reader.finish(&mut chart);
    chart
}

/// What is known while a diagram is read.
#[derive(Default)]
struct Reader {
    /// Each entity's place, by its name.
    named: HashMap<String, usize>,
    /// The entity whose attributes are being read.
    open: Option<usize>,
    /// The subgraphs that are open, the innermost last: for one too many, the one around it (`None`: none).
    groups: Vec<Option<usize>>,
    /// What each `classDef` asks for.
    classes: HashMap<String, Styling>,
    /// What `style` asks for, by an entity's name: laid over its classes.
    styles: Vec<(String, Styling)>,
}

impl Reader {
    fn line(&mut self, line: &str, chart: &mut Entities) -> Result<(), String> {
        if let Some(entity) = self.open {
            return self.block(line, entity, chart);
        }
        let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        match word {
            "direction" => {
                let way = Direction::named(rest).ok_or_else(|| format!("{} is no direction", text::clip(rest)))?;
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
                let (ids, classes) = rest.rsplit_once(char::is_whitespace).ok_or("class needs entities and a class")?;
                for id in ids.split(',') {
                    let entity = self.entity(&text::label(id), chart)?;
                    chart.tables[entity].classes.extend(classes.split(',').map(|class| class.trim().to_owned()));
                }
            }
            "style" => {
                let (ids, properties) =
                    rest.split_once(char::is_whitespace).ok_or("style needs an entity and what it sets")?;
                for id in ids.split(',') {
                    self.styles.push((text::label(id), Styling::read(properties)));
                }
            }
            "subgraph" => {
                let (id, title) = match rest.split_once('[') {
                    Some((id, title)) if rest.ends_with(']') && !id.trim().is_empty() => {
                        (text::label(id), text::label(&title[..title.len() - 1]))
                    }
                    _ => (text::label(rest), text::label(rest)),
                };
                let id = if id.is_empty() { format!("subgraph {}", chart.groups.len()) } else { id };
                let parent = self.group();
                if chart.groups.len() >= MOST {
                    self.groups.push(parent);
                    return Err("too many subgraphs".to_owned());
                }
                chart.groups.push(GroupDef { id, title, parent, direction: None });
                self.groups.push(Some(chart.groups.len() - 1));
            }
            "end" if rest.is_empty() => {
                self.groups.pop().ok_or("an end without a subgraph")?;
            }
            _ => self.statement(line, chart)?,
        }
        Ok(())
    }

    /// The subgraph that is open, if one is.
    fn group(&self) -> Option<usize> {
        self.groups.last().copied().flatten()
    }

    /// A relationship, or an entity with perhaps its attributes.
    fn statement(&mut self, line: &str, chart: &mut Entities) -> Result<(), String> {
        let (said, label) = match label_colon(line) {
            Some(at) => (&line[..at], Some(text::label(&line[at + 1..]))),
            None => (line, None),
        };
        if let Some((from, ends, identifying, to)) = relationship(said) {
            let from = self.mention(from, chart)?;
            let to = self.mention(to, chart)?;
            if chart.relations.len() < MOST {
                chart.relations.push(Relation { from, to, ends, identifying, text: label.unwrap_or_default() });
            }
            return Ok(());
        }
        if label.is_some() {
            return Err(format!("did not understand \"{}\"", text::clip(line)));
        }
        // `NAME`, `NAME {`, `NAME { type name … }`.
        let (name, block) = match outside(said, '{') {
            Some(at) => (&said[..at], Some(&said[at + 1..])),
            None => (said, None),
        };
        if words(name).len() != 1 {
            return Err(format!("did not understand \"{}\"", text::clip(line)));
        }
        let entity = self.mention(name, chart)?;
        if let Some(block) = block {
            self.open = Some(entity);
            self.block(block, entity, chart)?;
        }
        Ok(())
    }

    /// A line of an entity's block: attributes, perhaps the `}` that closes it.
    fn block(&mut self, line: &str, entity: usize, chart: &mut Entities) -> Result<(), String> {
        let body = match outside(line, '}') {
            Some(at) => {
                self.open = None;
                let after = line[at + 1..].trim();
                if !after.is_empty() {
                    attributes(&line[..at], &mut chart.tables[entity].attributes)?;
                    return Err(format!("did not understand \"{}\" after the }}", text::clip(after)));
                }
                &line[..at]
            }
            None => line,
        };
        attributes(body, &mut chart.tables[entity].attributes)
    }

    /// The entity a mention names (`NAME`, `"a name"`, `p[Person]`, `NAME:::class`), made if it is new.
    fn mention(&mut self, said: &str, chart: &mut Entities) -> Result<usize, String> {
        let said = said.trim();
        // Classes stand after the name and its alias.
        let tail = said.rfind(['"', ']']).map_or(0, |at| at + 1);
        let (named, classes) = match said[tail..].find(":::") {
            Some(at) => (&said[..tail + at], Some(&said[tail + at + 3..])),
            None => (said, None),
        };
        let (id, shown) = match named.strip_suffix(']').and_then(|inner| inner.split_once('[')) {
            Some((id, alias)) if !id.trim().is_empty() && !id.trim().starts_with('"') => {
                (text::label(id), Some(text::label(alias)))
            }
            _ => (text::label(named), None),
        };
        let entity = self.entity(&id, chart)?;
        let known = &mut chart.tables[entity];
        if let Some(shown) = shown.filter(|shown| !shown.is_empty()) {
            known.text = shown;
        }
        if let Some(classes) = classes {
            known
                .classes
                .extend(classes.split([',', ':']).map(str::trim).filter(|class| !class.is_empty()).map(str::to_owned));
        }
        Ok(entity)
    }

    /// The entity called `id`: the one there is, or a new one in the subgraph that is open.
    fn entity(&mut self, id: &str, chart: &mut Entities) -> Result<usize, String> {
        if id.is_empty() {
            return Err("an entity needs a name".to_owned());
        }
        if let Some(&entity) = self.named.get(id) {
            if chart.tables[entity].group.is_none() {
                chart.tables[entity].group = self.group();
            }
            return Ok(entity);
        }
        if chart.tables.len() >= MOST {
            return Err("too many entities".to_owned());
        }
        chart.tables.push(EntityDef {
            id: id.to_owned(),
            text: text::name(id),
            attributes: Vec::new(),
            group: self.group(),
            classes: Vec::new(),
            styling: Styling::default(),
        });
        self.named.insert(id.to_owned(), chart.tables.len() - 1);
        Ok(chart.tables.len() - 1)
    }

    /// Everything read: each entity gets the styling asked for it, its classes (the `default`
    /// one first) under its own `style`.
    fn finish(self, chart: &mut Entities) {
        let class = |name: &str| self.classes.get(name).copied().unwrap_or_default();
        for entity in &mut chart.tables {
            let mut styling = class("default");
            for name in &entity.classes {
                styling = styling.with(class(name));
            }
            entity.styling = styling;
        }
        for (id, styling) in &self.styles {
            if let Some(&entity) = self.named.get(id) {
                chart.tables[entity].styling = chart.tables[entity].styling.with(*styling);
            }
        }
    }
}

/// Where `wanted` stands in `line` outside quotes and brackets.
fn outside(line: &str, wanted: char) -> Option<usize> {
    let (mut quoted, mut depth) = (false, 0_u32);
    for (at, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '[' if !quoted => depth += 1,
            ']' if !quoted => depth = depth.saturating_sub(1),
            _ if c == wanted && !quoted && depth == 0 => return Some(at),
            _ => {}
        }
    }
    None
}

/// Where the colon stands that puts a relationship's label after it: outside quotes and
/// brackets, and not one of the three of `:::`.
fn label_colon(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let (mut quoted, mut depth) = (false, 0_u32);
    for (at, &b) in bytes.iter().enumerate() {
        match b {
            b'"' => quoted = !quoted,
            b'[' if !quoted => depth += 1,
            b']' if !quoted => depth = depth.saturating_sub(1),
            b':' if !quoted && depth == 0 => {
                let before = at > 0 && bytes[at - 1] == b':';
                let after = bytes.get(at + 1) == Some(&b':');
                if !before && !after {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}

/// The words of `text`, each quoted or bracketed run kept whole.
fn words(text: &str) -> Vec<&str> {
    let (mut found, mut start, mut quoted, mut depth) = (Vec::new(), None, false, 0_u32);
    for (at, c) in text.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '[' if !quoted => depth += 1,
            ']' if !quoted => depth = depth.saturating_sub(1),
            _ => {}
        }
        if c.is_whitespace() && !quoted && depth == 0 {
            if let Some(from) = start.take() {
                found.push(&text[from..at]);
            }
        } else if start.is_none() {
            start = Some(at);
        }
    }
    if let Some(from) = start {
        found.push(&text[from..]);
    }
    found
}

/// A relationship without its label: the entity it starts at, how many stand at each end,
/// whether it identifies, and the entity it ends at. Written with marks (`A ||--o{ B`, blanks
/// around the marks not needed) or in words (`A only one to zero or more B`).
fn relationship(said: &str) -> Option<(&str, (Many, Many), bool, &str)> {
    // Marks: two characters, `--` or `..`, two characters, outside quotes and brackets.
    let bytes = said.as_bytes();
    let (mut quoted, mut depth) = (false, 0_u32);
    for at in 0..bytes.len() {
        match bytes[at] {
            b'"' => quoted = !quoted,
            b'[' if !quoted => depth += 1,
            b']' if !quoted => depth = depth.saturating_sub(1),
            _ => {}
        }
        if quoted || depth > 0 || at < 2 || at + 4 > bytes.len() {
            continue;
        }
        let line = &bytes[at..at + 2];
        if line != b"--" && line != b".." {
            continue;
        }
        let (Some(left), Some(right)) = (said.get(at - 2..at), said.get(at + 2..at + 4)) else { continue };
        let (Some(start), Some(end)) = (Many::marked(left), Many::marked(right)) else { continue };
        let (from, to) = (said[..at - 2].trim(), said[at + 4..].trim());
        if from.is_empty() || to.is_empty() {
            return None;
        }
        return Some((from, (start, end), line == b"--", to));
    }
    // Words: the first entity, its end in words, `to` or `optionally to`, the other's end, the other.
    let found = words(said);
    let joint = found.iter().position(|word| *word == "to")?;
    let identifying = joint == 0 || found[joint - 1] != "optionally";
    let before = if identifying { joint } else { joint - 1 };
    let (from, start) = found.get(..before)?.split_first()?;
    let (to, end) = found.get(joint + 1..)?.split_last()?;
    let ends = (Many::worded(&start.join(" "))?, Many::worded(&end.join(" "))?);
    Some((from, ends, identifying, to))
}

/// The attributes on a line of a block: one or more of `type name [keys] ["comment"]`.
fn attributes(line: &str, into: &mut Vec<Attribute>) -> Result<(), String> {
    let found = words(line);
    let mut at = 0;
    while at < found.len() {
        let kind = found[at];
        let Some(name) = found.get(at + 1) else {
            return Err(format!("{} needs a type and a name", text::clip(kind)));
        };
        if !kind.starts_with(|c: char| c.is_alphabetic()) || name.starts_with('"') {
            return Err(format!("did not understand \"{}\"", text::clip(line)));
        }
        at += 2;
        let mut keys = Vec::new();
        // `*name` marks a primary key, as `PK` does.
        let name = match name.strip_prefix('*') {
            Some(name) => {
                keys.push(Key::Primary);
                name
            }
            None => name,
        };
        // Keys: `PK`, `PK, FK`, `PK,FK`.
        while let Some(word) = found.get(at) {
            let parts: Vec<&str> = word.split(',').map(str::trim).filter(|part| !part.is_empty()).collect();
            if parts.is_empty() && *word == "," {
                at += 1;
                continue;
            }
            let read: Option<Vec<Key>> = parts.iter().map(|part| Key::named(part)).collect();
            match read {
                Some(read) if !read.is_empty() => {
                    for key in read {
                        if !keys.contains(&key) {
                            keys.push(key);
                        }
                    }
                    at += 1;
                }
                _ => break,
            }
        }
        let mut comment = String::new();
        if let Some(word) = found.get(at).filter(|word| word.starts_with('"')) {
            comment = text::label(word);
            at += 1;
        }
        if into.len() < MOST_ROWS {
            into.push(Attribute { kind: text::name(kind), name: text::name(name), keys, comment });
        } else {
            return Err(format!("only the first {MOST_ROWS} attributes of an entity are drawn"));
        }
    }
    Ok(())
}

/// How a table is laid out inside its box: all from its top left.
#[derive(Debug, Clone, Default)]
struct Table {
    size: (f32, f32),
    /// How tall its header is.
    header: f32,
    /// Where each column starts: type, name, keys, comment.
    columns: [f32; 4],
    /// Each row's top and height.
    rows: Vec<(f32, f32)>,
    /// How tall a line of a row's code is, and a line of its comment.
    line: f32,
    small: f32,
}

impl Table {
    /// Measures an entity's table.
    fn of(entity: &EntityDef, measure: &dyn Measure) -> Self {
        let (title_w, title_h) = measure.text(&entity.text, Font::STRONG, Some(look::WRAP));
        let header = (title_h + 2.0 * HEAD_PAD).ceil();
        if entity.attributes.is_empty() {
            let (w, h) = look::boxed(measure, &entity.text, Font::STRONG);
            return Self { size: (w.max(NARROWEST), h), header: h, ..Self::default() };
        }
        let widest = |of: &dyn Fn(&Attribute) -> f32| entity.attributes.iter().map(of).fold(0.0_f32, f32::max).ceil();
        let types_w = widest(&|row| measure.text(&row.kind, Font::MONO, None).0);
        let names_w = widest(&|row| measure.text(&row.name, Font::MONO, None).0);
        let keys_w = widest(&|row| measure.text(&row.keys(), Font::CAPTION, None).0);
        let comment_w = widest(&|row| measure.text(&row.comment, Font::SMALL, Some(COMMENT_WRAP)).0);
        let line = measure.text("x", Font::MONO, None).1;
        let small = measure.text("x", Font::SMALL, None).1;
        let mut columns = [SIDE_PAD; 4];
        columns[1] = columns[0] + types_w + COLUMN_GAP;
        columns[2] = columns[1] + names_w + if keys_w > 0.0 { COLUMN_GAP } else { 0.0 };
        columns[3] = columns[2] + keys_w + if comment_w > 0.0 { COLUMN_GAP } else { 0.0 };
        let content = columns[3] + comment_w + SIDE_PAD;
        let mut rows = Vec::with_capacity(entity.attributes.len());
        let mut y = header + BODY_PAD;
        for row in &entity.attributes {
            let comment = if row.comment.is_empty() {
                0.0
            } else {
                measure.text(&row.comment, Font::SMALL, Some(COMMENT_WRAP)).1
            };
            let tall = (line.max(comment) + 2.0 * ROW_PAD).ceil();
            rows.push((y, tall));
            y += tall;
        }
        let width = content.max(title_w + 2.0 * SIDE_PAD).max(NARROWEST).ceil();
        Self { size: (width, (y + BODY_PAD).ceil()), header, columns: columns.map(f32::round), rows, line, small }
    }

    /// Draws the table of `entity` in `rect`.
    fn draw(&self, scene: &mut Scene, rect: Rect, entity: &EntityDef) {
        let styling = &entity.styling;
        let outline = look::outline();
        let stroke = Stroke {
            paint: styling.stroke.unwrap_or(outline.paint),
            width: styling.width.unwrap_or(outline.width),
            dash: styling.dash.unwrap_or(outline.dash),
        };
        let fill = styling.fill.unwrap_or(Paint::Role(Role::Node));
        // The header's band over the whole, then the rows' quieter ground over all but the band.
        scene.rect(rect, look::RADIUS, fill, Stroke::NONE);
        if !entity.attributes.is_empty() {
            let body = Rect::new(rect.x, rect.y + self.header, rect.w, rect.h - self.header);
            scene.rect(body, look::RADIUS, Role::Group, Stroke::NONE);
            scene.rect(Rect::new(body.x, body.y, body.w, look::RADIUS), 0.0, Role::Group, Stroke::NONE);
            let y = body.y;
            scene
                .line(vec![Point::new(rect.x, y), Point::new(rect.right(), y)], Stroke { dash: Dash::Solid, ..stroke });
        }
        scene.rect(rect, look::RADIUS, Paint::None, stroke);
        let ink = look::ink_on(fill, styling.ink);
        let name_at = Point::new(rect.center().x.round(), rect.y + self.header * 0.5);
        scene.text_at(name_at, (Align::Middle, Align::Middle), &entity.text, Font::STRONG, ink, Some(look::WRAP));
        for (row, &(top, _)) in entity.attributes.iter().zip(&self.rows) {
            // Every column's first line is centred on the row's first line.
            let middle = rect.y + top + ROW_PAD + self.line * 0.5;
            let x = |column: usize| rect.x + self.columns[column];
            let centred = (Align::Start, Align::Middle);
            scene.text_at(Point::new(x(0), middle), centred, &row.kind, Font::MONO, Role::Muted, None);
            scene.text_at(Point::new(x(1), middle), centred, &row.name, Font::MONO, Role::Ink, None);
            scene.text_at(Point::new(x(2), middle), centred, row.keys(), Font::CAPTION, Role::Faint, None);
            let top = Point::new(x(3), middle - self.small * 0.5);
            scene.text_at(
                top,
                (Align::Start, Align::Start),
                &row.comment,
                Font::SMALL,
                Role::Faint,
                Some(COMMENT_WRAP),
            );
        }
    }
}

/// Room asked of the layout for a relationship's label: the words' own, and along the flow
/// enough more that the crow's feet at both ends stand clear of them. A relationship without words
/// asks for none.
fn roomy((w, h): (f32, f32), direction: Direction) -> (f32, f32) {
    if w <= 0.0 {
        return (0.0, 0.0);
    }
    match direction {
        Direction::Down | Direction::Up => (w, h + 2.0 * LABEL_CLEAR),
        Direction::Right | Direction::Left => (w + 2.0 * LABEL_CLEAR, h),
    }
}

/// A side of a table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Side {
    Top,
    Bottom,
    Left,
    Right,
}

impl Side {
    /// The side of `rect` that `point` lies on, if it lies on one.
    fn of(rect: Rect, point: Point) -> Option<Self> {
        let near = |a: f32, b: f32| (a - b).abs() < 0.75;
        let across = point.x >= rect.x - 0.5 && point.x <= rect.right() + 0.5;
        let upright = point.y >= rect.y - 0.5 && point.y <= rect.bottom() + 0.5;
        if near(point.y, rect.y) && across {
            Some(Self::Top)
        } else if near(point.y, rect.bottom()) && across {
            Some(Self::Bottom)
        } else if near(point.x, rect.x) && upright {
            Some(Self::Left)
        } else if near(point.x, rect.right()) && upright {
            Some(Self::Right)
        } else {
            None
        }
    }

    /// The way out of the table through it.
    fn outward(self) -> (f32, f32) {
        match self {
            Self::Top => (0.0, -1.0),
            Self::Bottom => (0.0, 1.0),
            Self::Left => (-1.0, 0.0),
            Self::Right => (1.0, 0.0),
        }
    }

    /// Whether it lies level.
    fn level(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }
}

/// An end of a line on a side of a table: the line, whether it is the line's last end, and
/// where along the side it meets it.
type Joined = (usize, bool, f32);

/// Makes room for the crow's feet: the ends of lines that meet one side of a table are spread
/// so that no two feet touch, and each line leaves its table straight for as long as its foot
/// is, then bends smoothly back on to the way the layout gave it.
fn feet(routes: &mut [crate::graph::Route], ends: &[(usize, usize)], tables: &[Option<Rect>]) {
    // Each end that meets a side of a table: the line, which of its ends, the table and the side. In order, as
    // a line led straight at its one end may meet the other elsewhere.
    let mut sides: BTreeMap<(usize, Side), Vec<Joined>> = BTreeMap::new();
    for (index, (route, &(from, to))) in routes.iter().zip(ends).enumerate() {
        if from == to || route.points.len() < 2 {
            continue;
        }
        for (table, last) in [(from, false), (to, true)] {
            let Some(Some(rect)) = tables.get(table) else { continue };
            let point = if last { route.points[route.points.len() - 1] } else { route.points[0] };
            if let Some(side) = Side::of(*rect, point) {
                let along = if side.level() { point.x } else { point.y };
                sides.entry((table, side)).or_default().push((index, last, along));
            }
        }
    }
    for ((table, side), mut joined) in sides {
        let Some(Some(rect)) = tables.get(table) else { continue };
        joined.sort_by(|a, b| a.2.total_cmp(&b.2).then(a.0.cmp(&b.0)));
        let (low, high) = if side.level() { (rect.x, rect.right()) } else { (rect.y, rect.bottom()) };
        let wanted =
            spread(&joined.iter().map(|entry| entry.2).collect::<Vec<_>>(), low + FOOT_INSET, high - FOOT_INSET);
        for (&(index, last, _), along) in joined.iter().zip(wanted) {
            let points = &mut routes[index].points;
            if last {
                points.reverse();
            }
            let start = points[0];
            let start = if side.level() { Point::new(along, start.y) } else { Point::new(start.x, along) };
            straighten(points, start, side.outward());
            if last {
                points.reverse();
            }
        }
    }
}

/// Where ends at `places` along a side (in order) stand when no two are closer than
/// [`FOOT_GAP`], as near as can be to where they were, all between `low` and `high`. Where the
/// side is too short for that, they share it evenly.
fn spread(places: &[f32], low: f32, high: f32) -> Vec<f32> {
    let count = places.len();
    if count < 2 || places.windows(2).all(|pair| pair[1] - pair[0] >= FOOT_GAP - 0.01) {
        return places.to_vec();
    }
    let room = (high - low).max(0.0);
    let gap = FOOT_GAP.min(room / (count - 1) as f32);
    // Pushed apart from left to right, then the whole moved back to stand around where it was.
    let mut found = places.to_vec();
    for index in 1..count {
        found[index] = found[index].max(found[index - 1] + gap);
    }
    let shift = (places.iter().sum::<f32>() - found.iter().sum::<f32>()) / count as f32;
    let width = found[count - 1] - found[0];
    let first = (found[0] + shift).clamp(low, (high - width).max(low));
    let moved = first - found[0];
    found.iter().map(|place| (place + moved).round()).collect()
}

/// Leads the line through `points` out of `start` straight along `outward` for as long as a
/// crow's foot is, then on a smooth bend to where it first runs straight along the flow again
/// (through the words on it, or into the other table), as the layout bends its lines.
fn straighten(points: &mut Vec<Point>, start: Point, (dx, dy): (f32, f32)) {
    let Some(&first) = points.first() else { return };
    // Along the flow, from the side; and across it.
    let along = |point: Point| (point.x - first.x) * dx + (point.y - first.y) * dy;
    let across = |point: Point| if dx == 0.0 { point.x } else { point.y };
    let least = FOOT_STRAIGHT + FOOT_BEND;
    let mut found = None;
    for index in 1..points.len() {
        let (a, b) = (points[index - 1], points[index]);
        let straight = (across(a) - across(b)).abs() < 0.05 && along(b) > along(a) + 0.5;
        if straight && along(b) >= least {
            let reach = along(a).max(least);
            found = Some((a.toward(b, (reach - along(a)) / (along(b) - along(a))), index));
            break;
        }
    }
    let Some((anchor, index)) = found else { return };
    let off = Point::new(start.x + dx * FOOT_STRAIGHT, start.y + dy * FOOT_STRAIGHT);
    let half = (along(anchor) - FOOT_STRAIGHT) * 0.5;
    let mut led = vec![start];
    led.extend(Scene::curve(&[
        off,
        Point::new(off.x + dx * half, off.y + dy * half),
        Point::new(anchor.x - dx * half, anchor.y - dy * half),
        anchor,
    ]));
    led.extend_from_slice(&points[index..]);
    led.dedup_by(|a, b| a.distance(*b) < 0.01);
    *points = led;
}

/// The first `length` of the line through `points`, from its start or (`end`) from its end.
fn stretch(points: &[Point], end: bool, length: f32) -> Vec<Point> {
    let mut walk: Vec<Point> = if end { points.iter().rev().copied().collect() } else { points.to_vec() };
    let mut left = length;
    let mut found = Vec::new();
    for index in 1..walk.len() {
        let (a, b) = (walk[index - 1], walk[index]);
        found.push(a);
        let step = a.distance(b);
        if step >= left {
            if step > 0.0 {
                found.push(a.toward(b, left / step));
            }
            return found;
        }
        left -= step;
    }
    walk.truncate(found.len() + 1);
    walk
}

/// A relationship of a table with itself: a bow out of the side the layout left room at (the
/// right, or the bottom where the diagram flows sideways; `opposite`, as the second of two does), each end
/// leaving straight for its crow's foot, its words beside the bow.
fn bow(rect: Rect, direction: Direction, plate: (f32, f32), opposite: bool) -> crate::graph::Route {
    let sideways = matches!(direction, Direction::Right | Direction::Left);
    let center = rect.center();
    // Across the side from its middle, and out of it.
    let point = |across: f32, out: f32| match (sideways, opposite) {
        (true, false) => Point::new((center.x + across).round(), rect.bottom() + out),
        (true, true) => Point::new((center.x + across).round(), rect.y - out),
        (false, false) => Point::new(rect.right() + out, (center.y + across).round()),
        (false, true) => Point::new(rect.x - out, (center.y + across).round()),
    };
    let apart = (FOOT_GAP * 0.5).min(if sideways { rect.w } else { rect.h } * 0.5 - 4.0).max(4.0);
    let (foot, swing) = (FOOT_STRAIGHT, FOOT_STRAIGHT + apart * 1.4);
    let mut points = vec![point(-apart, 0.0)];
    points.extend(Scene::curve(&[point(-apart, foot), point(-apart, swing), point(apart, swing), point(apart, foot)]));
    points.push(point(apart, 0.0));
    // The bow reaches three quarters of the way to its control points.
    let reach = foot + (swing - foot) * 0.75;
    let label = point(0.0, reach + 4.0 + if sideways { plate.1 } else { plate.0 } * 0.5);
    crate::graph::Route { points, label }
}

impl Chart for Entities {
    fn layout(&self, measure: &dyn Measure, _: f32) -> Scene {
        let mut scene = Scene::default();
        if self.tables.is_empty() {
            return scene;
        }
        // A name that is a subgraph's stands for the subgraph: a line to it ends at its frame.
        let group_named = |id: &str| self.groups.iter().position(|group| group.id == id);
        let stands_for: Vec<Option<usize>> = self.tables.iter().map(|entity| group_named(&entity.id)).collect();
        let tables: Vec<Table> = self.tables.iter().map(|entity| Table::of(entity, measure)).collect();
        let plates: Vec<(f32, f32)> =
            self.relations.iter().map(|relation| look::plate(measure, &relation.text)).collect();
        let end = |entity: usize| stands_for[entity].map_or(End::Node(entity), End::Group);
        let graph = Graph {
            direction: self.direction,
            nodes: self
                .tables
                .iter()
                .zip(&tables)
                .zip(&stands_for)
                .map(|((entity, table), stands)| Node {
                    size: if stands.is_some() { (0.0, 0.0) } else { table.size },
                    group: entity.group,
                    pointed: false,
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
                .relations
                .iter()
                .zip(&plates)
                .map(|(relation, plate)| Edge {
                    from: end(relation.from),
                    to: end(relation.to),
                    label: roomy(*plate, self.direction),
                    span: 1,
                })
                .collect(),
        };
        let mut placed = graph.place();
        let tables_at: Vec<Option<Rect>> =
            placed.nodes.iter().zip(&stands_for).map(|(rect, stands)| stands.is_none().then_some(*rect)).collect();
        let ends: Vec<(usize, usize)> = self.relations.iter().map(|relation| (relation.from, relation.to)).collect();
        feet(&mut placed.edges, &ends, &tables_at);
        let mut bowed = vec![0; self.tables.len()];
        for ((relation, route), plate) in self.relations.iter().zip(&mut placed.edges).zip(&plates) {
            if let (true, Some(Some(rect))) = (relation.from == relation.to, tables_at.get(relation.from)) {
                let group = self.tables[relation.from].group;
                let direction = group.and_then(|group| self.groups[group].direction).unwrap_or(self.direction);
                *route = bow(*rect, direction, *plate, bowed[relation.from] % 2 == 1);
                bowed[relation.from] += 1;
            }
        }
        for (nth, rect) in placed.groups.iter().enumerate() {
            look::group(&mut scene, *rect, nth);
        }
        for (relation, route) in self.relations.iter().zip(&placed.edges) {
            let stroke = if relation.identifying {
                look::edge()
            } else {
                // The feet stand on solid ends, so that the dashes do not break their marks.
                for end in [false, true] {
                    scene.line(stretch(&route.points, end, FOOT_STRAIGHT - 2.0), look::edge());
                }
                look::edge().dashed(Dash::Dashed)
            };
            scene.arrow(route.points.clone(), stroke, (relation.ends.0.head(), relation.ends.1.head()));
        }
        let lines: Vec<&[Point]> = placed.edges.iter().map(|route| route.points.as_slice()).collect();
        for (nth, (group, rect)) in self.groups.iter().zip(&placed.groups).enumerate() {
            look::group_caption(&mut scene, measure, *rect, (&group.title, look::group_ground(nth)), &lines);
        }
        for (((entity, table), rect), stands) in self.tables.iter().zip(&tables).zip(&placed.nodes).zip(&stands_for) {
            if stands.is_none() {
                table.draw(&mut scene, *rect, entity);
            }
        }
        for ((relation, route), plate) in self.relations.iter().zip(&placed.edges).zip(&plates) {
            if route.points.len() >= 2 {
                // Inside a subgraph the plate is of the subgraph's ground, not the canvas's.
                let grounds = placed.groups.iter().enumerate().map(|(nth, group)| (*group, look::group_ground(nth)));
                let ground = look::ground(Rect::around(route.label, *plate), grounds);
                look::on_line(&mut scene, route.label, *plate, &relation.text, ground);
            }
        }
        scene
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Item, Roughly};

    fn parsed(text: &str) -> (Entities, Vec<crate::Problem>) {
        let (_, _, mut source) = crate::read(text).expect("a diagram");
        let chart = read(&mut source);
        (chart, source.problems)
    }

    fn entity<'a>(chart: &'a Entities, id: &str) -> &'a EntityDef {
        chart.tables.iter().find(|entity| entity.id == id).unwrap_or_else(|| panic!("no entity {id}"))
    }

    #[test]
    fn every_end_is_read_from_its_marks_and_its_words() {
        use Many::{One, OneOrMore, ZeroOrMore, ZeroOrOne};
        let ends = |text: &str| {
            let (chart, problems) = parsed(&format!("erDiagram\n {text}"));
            assert_eq!((problems, chart.tables.len()), (Vec::new(), 2), "{text}");
            let relation = &chart.relations[0];
            (relation.ends, relation.identifying, relation.text.clone())
        };
        let places = || "places".to_owned();
        assert_eq!(ends("A ||--o{ B : places"), ((One, ZeroOrMore), true, places()));
        assert_eq!(ends("A |o..|{ B : places"), ((ZeroOrOne, OneOrMore), false, places()));
        assert_eq!(ends("A }o--o| B : places"), ((ZeroOrMore, ZeroOrOne), true, places()));
        assert_eq!(ends("A }|..|| B : places"), ((OneOrMore, One), false, places()));
        assert_eq!(ends("A o{--|| B : places"), ((ZeroOrMore, One), true, places()), "a mirrored mark");
        assert_eq!(ends("LINE-ITEM||--||id2 : \"is in\""), ((One, One), true, "is in".to_owned()));
        assert_eq!(ends("A only one to zero or more B : makes"), ((One, ZeroOrMore), true, "makes".to_owned()));
        assert_eq!(ends("A 1 to zero or many B : x"), ((One, ZeroOrMore), true, "x".to_owned()));
        assert_eq!(ends("A many(0) optionally to 0+ B : is"), ((ZeroOrMore, ZeroOrMore), false, "is".to_owned()));
        assert_eq!(ends("A one or zero to 1+ B : y"), ((ZeroOrOne, OneOrMore), true, "y".to_owned()));
        assert_eq!(ends("A many(1) to one or many B : \"\""), ((OneOrMore, OneOrMore), true, String::new()));
        assert_eq!(ends("A ||--o{ B"), ((One, ZeroOrMore), true, String::new()), "the label may be left out");
    }

    #[test]
    fn entities_their_attributes_and_their_names_are_read() {
        let (chart, problems) = parsed(
            "erDiagram\n CUSTOMER {\n  string name PK \"The name, in full\"\n  string(99) firstName\n  string[] tags UK\n  \
             int id PK, FK\n  int other PK,FK \"both\"\n  string? middle\n  int *code\n }\n p[Person] { string first string last }\n \
             \"This ❤ Unicode\"\n a[\"Customer Account\"]\n p ||--o| a : has\n CAR:::fast {\n  string make\n }",
        );
        assert_eq!(problems, []);
        let customer = entity(&chart, "CUSTOMER");
        let rows: Vec<(&str, &str, String, &str)> = customer
            .attributes
            .iter()
            .map(|row| (row.kind.as_str(), row.name.as_str(), row.keys(), row.comment.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                ("string", "name", "PK".to_owned(), "The name, in full"),
                ("string(99)", "firstName", String::new(), ""),
                ("string[]", "tags", "UK".to_owned(), ""),
                ("int", "id", "PK, FK".to_owned(), ""),
                ("int", "other", "PK, FK".to_owned(), "both"),
                ("string?", "middle", String::new(), ""),
                ("int", "code", "PK".to_owned(), ""),
            ]
        );
        let person = entity(&chart, "p");
        assert_eq!((person.text.as_str(), person.attributes.len()), ("Person", 2));
        assert_eq!(entity(&chart, "This ❤ Unicode").text, "This ❤ Unicode");
        assert_eq!(entity(&chart, "a").text, "Customer Account");
        assert_eq!(entity(&chart, "CAR").classes, ["fast"]);
        assert_eq!(chart.relations.len(), 1);
    }

    #[test]
    fn direction_subgraphs_and_styles_are_read() {
        let (chart, problems) = parsed(
            "erDiagram\n direction LR\n classDef default stroke:#111\n classDef hot fill:#f00,color:white\n \
             subgraph shop [The shop]\n  direction TB\n  ORDER:::hot ||--|{ ITEM : holds\n end\n PERSON:::hot,cold ||--o{ ORDER : places\n \
             class ITEM hot\n style ITEM fill:#00f\n shop ||--|| PERSON : serves",
        );
        assert_eq!(problems, []);
        assert_eq!(chart.direction, Direction::Right);
        assert_eq!(chart.groups[0].title, "The shop");
        assert_eq!(chart.groups[0].direction, Some(Direction::Down));
        assert_eq!(entity(&chart, "ORDER").group, Some(0));
        assert_eq!(entity(&chart, "PERSON").group, None);
        assert_eq!(entity(&chart, "PERSON").classes, ["hot", "cold"]);
        assert_eq!(entity(&chart, "ORDER").styling.fill, Some(Paint::Rgb(255, 0, 0)));
        assert_eq!(entity(&chart, "ORDER").styling.stroke, Some(Paint::Rgb(17, 17, 17)));
        assert_eq!(entity(&chart, "ITEM").styling.fill, Some(Paint::Rgb(0, 0, 255)));
        // The subgraph's name is no table of its own: the line to it ends at its frame.
        let scene = chart.layout(&Roughly, 800.0);
        let said = |words: &str| {
            scene.items.iter().filter(|item| matches!(item, Item::Text { text, .. } if text == words)).count()
        };
        assert_eq!((said("shop"), said("The shop"), said("PERSON")), (0, 1, 1));
    }

    #[test]
    fn what_makes_no_sense_is_said_and_the_rest_is_drawn() {
        let (chart, problems) = parsed(
            "erDiagram\n A ||--o{ B : fine\n A ||--o{ : no other\n direction sideways\n C {\n  string\n  123 name\n  int ok\n } junk\n \
             D one to E : words wrong\n end\n F G H\n G {\n  int x",
        );
        let lines: Vec<usize> = problems.iter().map(|problem| problem.line).collect();
        assert_eq!(lines, [3, 4, 6, 7, 9, 10, 11, 12, 14], "{problems:?}");
        assert_eq!(entity(&chart, "C").attributes.len(), 1);
        assert_eq!(chart.relations.len(), 1);
        assert!(chart.layout(&Roughly, 800.0).items.len() > 6);
        // Hostile: many entities, many attributes, deep nesting, odd words.
        let many =
            (0..2000).fold(String::from("erDiagram\n"), |text, n| text + &format!("E{n} ||--o{{ E{} : x\n", n + 1));
        let (large, problems) = parsed(&many);
        assert!(large.tables.len() <= MOST && large.relations.len() <= MOST && !problems.is_empty());
        let rows = (0..500).fold(String::from("erDiagram\n T {\n"), |text, n| text + &format!("int c{n}\n"));
        let (wide, problems) = parsed(&format!("{rows}}}"));
        assert!(entity(&wide, "T").attributes.len() == MOST_ROWS && !problems.is_empty());
        assert!(wide.layout(&Roughly, 800.0).items.len() > MOST_ROWS);
        let nested = format!("erDiagram\n{} A ||--|| B : x\n", " subgraph s\n".repeat(300));
        assert!(parsed(&nested).0.layout(&Roughly, 800.0).width.is_finite());
        for odd in [
            "{",
            "}",
            "||--o{",
            "A ||--",
            ":::",
            "A:::",
            "\"",
            "[",
            "a[",
            "a[]",
            "to",
            "A to B",
            "é ||..|| ü : ∑",
            "\"x\" {",
        ] {
            let (chart, _) = parsed(&format!("erDiagram\n {odd}"));
            let scene = chart.layout(&Roughly, 800.0);
            assert!(scene.bounds(&Roughly).is_none_or(|bounds| bounds.w.is_finite()), "{odd}");
        }
    }

    #[test]
    fn a_table_lines_up_its_columns_and_its_lines_meet_its_edge() {
        let chart = crate::parse(
            "erDiagram\n CUSTOMER ||--o{ ORDER : places\n CUSTOMER {\n  string name PK \"full name\"\n  int age\n }\n \
             ORDER {\n  int id PK\n  int customer FK\n }",
        )
        .unwrap();
        assert_eq!(chart.problems, []);
        let scene = chart.layout(&Roughly, 800.0);
        let all = Rect::new(0.0, 0.0, scene.width, scene.height);
        assert!(all.holds(scene.bounds(&Roughly).unwrap(), 0.01));
        // The names of one table's rows start at one place, and their types at another.
        let starts = |wanted: &[&str]| -> Vec<f32> {
            scene
                .items
                .iter()
                .filter_map(|item| match item {
                    Item::Text { text, at, .. } if wanted.contains(&text.as_str()) => Some(at.x),
                    _ => None,
                })
                .collect()
        };
        let names = starts(&["name", "age"]);
        let kinds = starts(&["string", "int"]);
        assert_eq!(names.len(), 2);
        assert!((names[0] - names[1]).abs() < 0.01 && kinds.iter().all(|x| *x < names[0]));
        // The tables do not overlap, and the line runs from one to the other.
        let tables: Vec<Rect> = scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Rect { rect, fill: Paint::None, .. } => Some(*rect),
                _ => None,
            })
            .collect();
        assert_eq!(tables.len(), 2);
        assert!(!tables[0].overlaps(tables[1]));
        let edge = scene.items.iter().find_map(|item| match item {
            Item::Line { points, stroke } if stroke.paint == Paint::Role(Role::Edge) && points.len() >= 2 => {
                Some(points)
            }
            _ => None,
        });
        let edge = edge.unwrap();
        let near = |point: Point| {
            tables.iter().any(|table| table.grown(1.0).holds(Rect::new(point.x, point.y, 0.0, 0.0), 0.0))
        };
        assert!(near(edge[0]) && near(edge[edge.len() - 1]));
    }

    #[test]
    fn ends_on_one_side_are_spread_and_leave_straight() {
        assert_eq!(spread(&[100.0, 112.0, 124.0], 0.0, 400.0), [88.0, 112.0, 136.0], "around where they were");
        assert_eq!(spread(&[0.0, 2.0], 10.0, 400.0), [10.0, 34.0], "inside the side");
        assert_eq!(spread(&[50.0, 51.0, 52.0], 40.0, 60.0), [40.0, 50.0, 60.0], "sharing a short side");
        assert_eq!(spread(&[10.0, 90.0], 0.0, 100.0), [10.0, 90.0], "far enough apart already");
        let chart = crate::parse(
            "erDiagram\n HUB ||--o{ A : a\n HUB ||--o{ B : b\n HUB }o..|| C : c\n HUB |o--|{ D : d\n HUB ||--o| HUB : self",
        )
        .unwrap();
        let scene = chart.layout(&Roughly, 800.0);
        let lines: Vec<&Vec<Point>> = scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Line { points, stroke } if stroke.paint == Paint::Role(Role::Edge) && points.len() > 4 => {
                    Some(points)
                }
                _ => None,
            })
            .collect();
        assert!(lines.len() >= 5);
        // Every line leaves and arrives straight for as long as a foot is.
        for points in &lines {
            for (a, b) in [(points[0], points[1]), (points[points.len() - 1], points[points.len() - 2])] {
                assert!((a.x - b.x).abs() < 0.01 || (a.y - b.y).abs() < 0.01, "{a:?} {b:?}");
                assert!(a.distance(b) >= FOOT_STRAIGHT - 0.01, "{a:?} {b:?}");
            }
        }
        // No two ends that leave the hub's bottom stand closer than two feet.
        let mut starts: Vec<f32> = lines.iter().map(|points| points[0]).filter(|p| p.y < 100.0).map(|p| p.x).collect();
        starts.sort_by(f32::total_cmp);
        assert!(starts.windows(2).all(|pair| pair[1] - pair[0] >= FOOT_GAP - 0.01), "{starts:?}");
        // The dashed line's ends are drawn solid under its dashes.
        let solid =
            |points: &Vec<Point>| points.len() >= 2 && points[0].distance(points[points.len() - 1]) < FOOT_STRAIGHT;
        assert!(
            scene.items.iter().any(
                |item| matches!(item, Item::Line { points, stroke } if stroke.dash == Dash::Solid && solid(points))
            )
        );
    }

    #[test]
    fn the_same_text_is_drawn_the_same_each_time() {
        // Lines without words have little room, where straightening one end moves where the other starts.
        let many = (0..8).fold(String::from("erDiagram\n"), |text, n| text + &format!(" HUB ||--o{{ T{n} : \"\"\n"));
        let drawn = || format!("{:?}", parsed(&(many.clone() + " T1 ||--|| T5 : \"\"")).0.layout(&Roughly, 760.0));
        let first = drawn();
        assert!((0..20).all(|_| drawn() == first));
    }

    #[test]
    fn words_of_a_table_with_itself_lie_on_nothing_else() {
        for direction in ["TB", "LR"] {
            let (chart, problems) = parsed(&format!(
                "erDiagram\n direction {direction}\n A ||--o{{ B : \"\"\n A ||--o{{ C : \"\"\n B ||--o{{ B : \"reports to whoever leads\"\n \
                 B ||--|| B : \"stands in for\""
            ));
            assert_eq!(problems, []);
            chart.layout(&Roughly, 760.0).assert_words_apart(0.0);
        }
    }

    #[test]
    fn no_two_tables_of_a_sample_overlap() {
        for text in [
            include_str!("../samples/entity-1-shop.mmd"),
            include_str!("../samples/entity-2-tiny.mmd"),
            include_str!("../samples/entity-3-platform.mmd"),
            include_str!("../samples/entity-4-words.mmd"),
            include_str!("../samples/entity-5-plain.mmd"),
        ] {
            let scene = crate::parse(text).unwrap().layout(&Roughly, 760.0);
            let tables: Vec<Rect> = scene
                .items
                .iter()
                .filter_map(|item| match item {
                    Item::Rect { rect, fill: Paint::None, .. } => Some(*rect),
                    _ => None,
                })
                .collect();
            for (index, table) in tables.iter().enumerate() {
                assert!(tables[index + 1..].iter().all(|other| !table.overlaps(*other)), "{text}");
            }
        }
    }
}
