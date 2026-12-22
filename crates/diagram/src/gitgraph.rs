//! Git graphs (`gitGraph`): commits on the lanes of their branches, in the order they were
//! written, with where each branch leaves the one it grew from and where it is merged back.
//!
//! What is read: `gitGraph` with `LR:` (the default), `TB:` or `BT:`; `commit` with `id:`,
//! `tag:` (as many as given), `type:` (`NORMAL`, `REVERSE`, `HIGHLIGHT`) and `msg:`, in any
//! order; `branch name` with `order:`; `checkout name` and `switch name`; `merge name` with
//! `id:`, `tag:` and `type:`; `cherry-pick id:` with `parent:` and `tag:`. Names and values may be
//! quoted. What git would refuse (a branch that is not there, a merge with nothing new, a
//! cherry-pick from the branch itself) is said and left out, and the rest drawn.
//!
//! Left to right, a branch is a lane with its name at its left, each commit's id under it and
//! its tags over it. Top to bottom (or bottom to top) a branch is a column under its name and
//! each commit a row, with its id, tags and message beside the lanes, as `git log --graph`
//! shows them.

use std::collections::{HashMap, HashSet};

use crate::look;
use crate::scene::{Align, Dash, Font, Head, Measure, Point, Rect, Role, Scene, Stroke};
use crate::text;
use crate::{Chart, Source};

/// The most commits read: more are left out, and said.
const MOST: usize = 400;
/// The most branches read.
const BRANCHES: usize = 32;
/// The most tags drawn on one commit.
const TAGS: usize = 6;
/// The branch there is before any is made.
const MAIN: &str = "main";

/// How a commit id is set: small, in the fixed-width face.
const ID: Font = Font { size: 11.0, bold: false, mono: true };
/// Half the width of a commit's mark.
const DOT: f32 = 6.5;
/// How wide a lane and the lines between lanes are drawn.
const LANE: f32 = 2.0;
/// How far from a commit, of the way to the next, a line turns to another lane.
const TURN: f32 = 0.4;
/// How round a line's turns are, at most.
const BEND: f32 = 10.0;
/// Between a commit's mark and its id, or its lowest tag.
const NEAR: f32 = 6.0;
/// Between words and a line that runs past them, at least.
const CLEAR: f32 = 5.0;
/// The widest an id or a tag is drawn; longer ones are cut short.
const WIDEST: f32 = 132.0;
/// The widest a message is drawn beside its commit.
const MESSAGE: f32 = 420.0;
/// Between commits along the lanes, at least: across, and down.
const STEP: (f32, f32) = (48.0, 32.0);
/// Between lanes, at least: across, and down.
const GAP: (f32, f32) = (52.0, 28.0);
/// How tall a tag stands.
const TAG_H: f32 = 20.0;
/// How tall a branch's name stands.
const PILL_H: f32 = 22.0;
/// How far the point of a tag reaches out of it.
const POINT: f32 = 7.0;

/// The way the commits follow each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Way {
    /// Left to right (`LR`).
    #[default]
    Right,
    /// Top to bottom (`TB`).
    Down,
    /// Bottom to top (`BT`).
    Up,
}

/// The way a `gitGraph` header names (`LR:`, `TB:`, `BT:`), the default for none.
fn way(header: &str) -> Option<Way> {
    Some(match header.trim().trim_end_matches(':').trim() {
        "" | "LR" => Way::Right,
        "TB" | "TD" => Way::Down,
        "BT" => Way::Up,
        _ => return None,
    })
}

/// How a commit is marked on its lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    /// A plain commit: a dot.
    Normal,
    /// One that stands out (`type: HIGHLIGHT`): a square.
    Highlight,
    /// One that undoes another (`type: REVERSE`): a dot with a cross.
    Reverse,
    /// A merge: a ring with a dot in it.
    Merge,
    /// A cherry-pick: a ring with two small dots in it.
    Pick,
}

/// Where a commit's id is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Named {
    /// The text gave it.
    Written,
    /// It is the id of the commit it was cherry-picked from, primed.
    Copied,
    /// The text gave none: it has one made up to tell it apart, which says nothing and is not drawn.
    Nowhere,
}

/// A commit, read.
#[derive(Debug, Clone, PartialEq)]
struct Commit {
    id: String,
    /// Where the id is from.
    named: Named,
    branch: usize,
    /// The commit it follows, then the one merged into it.
    parents: Vec<usize>,
    /// The commit it was cherry-picked from.
    picked: Option<usize>,
    tags: Vec<String>,
    message: String,
    mark: Mark,
}

/// A branch, read.
#[derive(Debug, Clone, PartialEq)]
struct Branch {
    name: String,
    /// Where `order:` asks its lane to be.
    order: Option<i64>,
    /// Its newest commit.
    head: Option<usize>,
}

/// A git graph, read.
#[derive(Debug)]
struct GitGraph {
    way: Way,
    branches: Vec<Branch>,
    commits: Vec<Commit>,
}

/// Reads a git graph.
pub(crate) fn parse(source: &mut Source) -> Box<dyn Chart> {
    Box::new(read(source))
}

/// Reads a git graph, for the tests too.
fn read(source: &mut Source) -> GitGraph {
    let lines = std::mem::take(&mut source.lines);
    let mut chart = GitGraph {
        way: way(source.header).unwrap_or_default(),
        branches: vec![Branch { name: MAIN.to_owned(), order: None, head: None }],
        commits: Vec::new(),
    };
    if way(source.header).is_none() {
        source.problem(source.number, format!("{} is no direction", source.header.trim()));
    }
    let mut reader = Reader::default();
    for line in &lines {
        let said = line.text.trim().trim_end_matches(';').trim();
        if let Err(problem) = reader.statement(said, &mut chart) {
            source.problem(line.number, problem);
        }
    }
    chart
}

/// A piece of a statement: a name that ends in a colon, or a word (quoted or not).
#[derive(Debug, Clone, PartialEq)]
enum Token {
    Key(String),
    Word(String),
}

/// The pieces of what follows a statement's first word: `name "quoted value" key: value`.
fn tokens(text: &str) -> Result<Vec<Token>, String> {
    let mut out = Vec::new();
    let mut rest = text.trim_start();
    while let Some(first) = rest.chars().next() {
        if out.len() > 64 {
            return Err("more than a statement says".into());
        }
        if first == '"' || first == '\'' {
            let body = &rest[1..];
            let end = body.find(first).ok_or("a quote that is never closed")?;
            out.push(Token::Word(text::label(&body[..end])));
            rest = body[end + 1..].trim_start();
        } else if first == ':' {
            // `id : "x"`: the colon belongs to the name before it.
            match out.pop() {
                Some(Token::Word(word)) => out.push(Token::Key(word)),
                _ => return Err("a colon with no name before it".into()),
            }
            rest = rest[1..].trim_start();
        } else {
            let end = rest.find(|c: char| c.is_whitespace() || c == ':' || c == '"').unwrap_or(rest.len());
            let word = rest[..end].to_owned();
            rest = &rest[end..];
            if let Some(after) = rest.strip_prefix(':') {
                out.push(Token::Key(word));
                rest = after.trim_start();
            } else {
                out.push(Token::Word(text::label(&word)));
                rest = rest.trim_start();
            }
        }
    }
    Ok(out)
}

/// What a statement may say about the commit or branch it makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    Id,
    Tag,
    Type,
    Msg,
    Order,
    Parent,
}

impl Key {
    /// The key a name stands for.
    fn named(name: &str) -> Option<Self> {
        Some(match name.trim() {
            "id" => Self::Id,
            "tag" => Self::Tag,
            "type" => Self::Type,
            "msg" => Self::Msg,
            "order" => Self::Order,
            "parent" => Self::Parent,
            _ => return None,
        })
    }
}

/// The keys and values in `tokens`, of those `allowed`, and the first thing among them that
/// was not understood.
fn attributes(tokens: &[Token], allowed: &[Key]) -> (Vec<(Key, String)>, Option<String>) {
    let (mut out, mut problem) = (Vec::new(), None);
    let mut walk = tokens.iter().peekable();
    while let Some(token) = walk.next() {
        match token {
            Token::Key(name) => {
                let Some(Token::Word(value)) = walk.next_if(|next| matches!(next, Token::Word(_))) else {
                    problem.get_or_insert_with(|| format!("{name}: needs a value"));
                    continue;
                };
                match Key::named(name).filter(|key| allowed.contains(key)) {
                    Some(key) => out.push((key, value.clone())),
                    None => _ = problem.get_or_insert_with(|| format!("{name}: is not read here")),
                }
            }
            // `commit "words"`: its message, as with `msg:`.
            Token::Word(word) if allowed.contains(&Key::Msg) && out.iter().all(|(key, _)| *key != Key::Msg) => {
                out.push((Key::Msg, word.clone()));
            }
            Token::Word(word) => _ = problem.get_or_insert_with(|| format!("{word} is not read here")),
        }
    }
    (out, problem)
}

/// The name a statement starts with, and the tokens after it.
fn named(tokens: &[Token]) -> Result<(String, &[Token]), String> {
    match tokens.split_first() {
        Some((Token::Word(name), rest)) if !name.is_empty() => Ok((name.clone(), rest)),
        _ => Err("a branch's name is missing".into()),
    }
}

/// The mark a `type:` names.
fn kind(value: &str) -> Option<Mark> {
    Some(match value.to_ascii_uppercase().as_str() {
        "NORMAL" => Mark::Normal,
        "HIGHLIGHT" => Mark::Highlight,
        "REVERSE" => Mark::Reverse,
        _ => return None,
    })
}

/// A short id for the commit at `index`, the same each time the text is read: a hash of its
/// place, as git's ids look.
fn made_up(index: usize) -> String {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in (index as u64 + 1).to_le_bytes() {
        hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    }
    format!("{:07x}", hash >> 4)
}

/// What is known while a git graph is read.
#[derive(Default)]
struct Reader {
    /// The branch commits go to.
    current: usize,
    /// Each commit's place, by its id.
    ids: HashMap<String, usize>,
    /// Whether it was said that there are more commits, and more branches, than are drawn.
    said: (bool, bool),
}

impl Reader {
    fn statement(&mut self, statement: &str, chart: &mut GitGraph) -> Result<(), String> {
        let (word, rest) = statement.split_once(char::is_whitespace).unwrap_or((statement, ""));
        let tokens = tokens(rest)?;
        match word {
            "commit" => {
                let (attributes, problem) = attributes(&tokens, &[Key::Id, Key::Tag, Key::Type, Key::Msg]);
                self.commit(chart, &attributes, Vec::new(), None)?;
                problem.map_or(Ok(()), Err)
            }
            "branch" => {
                let (name, rest) = named(&tokens)?;
                let (attributes, problem) = attributes(rest, &[Key::Order]);
                if chart.branches.iter().any(|branch| branch.name == name) {
                    return Err(format!("there is a branch {name} already"));
                }
                if chart.branches.len() >= BRANCHES {
                    return self.too_many(true, format!("only the first {BRANCHES} branches are drawn"));
                }
                let mut order = None;
                for (_, value) in attributes {
                    order = Some(value.trim().parse::<i64>().map_err(|_| format!("{value} is no order"))?);
                }
                let head = chart.branches.get(self.current).and_then(|branch| branch.head);
                chart.branches.push(Branch { name, order, head });
                self.current = chart.branches.len() - 1;
                problem.map_or(Ok(()), Err)
            }
            "checkout" | "switch" => {
                let (name, rest) = named(&tokens)?;
                self.current = branch(chart, &name)?;
                if rest.is_empty() { Ok(()) } else { Err(format!("{word} takes only a branch")) }
            }
            "merge" => {
                let (name, rest) = named(&tokens)?;
                let (attributes, problem) = attributes(rest, &[Key::Id, Key::Tag, Key::Type]);
                let other = branch(chart, &name)?;
                let into = chart.branches.get(self.current).map(|branch| branch.name.clone()).unwrap_or_default();
                if other == self.current {
                    return Err(format!("{name} cannot be merged into itself"));
                }
                let head = |branch: usize| chart.branches.get(branch).and_then(|branch| branch.head);
                let theirs = head(other).ok_or_else(|| format!("{name} has no commits to merge"))?;
                let ours = head(self.current).ok_or_else(|| format!("{into} has no commit to merge into"))?;
                if reaches(chart, ours, theirs) {
                    return Err(format!("{name} has nothing that {into} has not"));
                }
                self.commit(chart, &attributes, vec![theirs], None)?;
                problem.map_or(Ok(()), Err)
            }
            "cherry-pick" => {
                let (attributes, problem) = attributes(&tokens, &[Key::Id, Key::Tag, Key::Parent]);
                let given = |want: Key| attributes.iter().find(|(key, _)| *key == want).map(|(_, value)| value.clone());
                let id = given(Key::Id).ok_or("cherry-pick needs the id of a commit")?;
                let picked = self.ids.get(&id).copied().ok_or_else(|| format!("there is no commit {id}"))?;
                let commit = chart.commits.get(picked).ok_or_else(|| format!("there is no commit {id}"))?;
                if commit.branch == self.current {
                    return Err(format!("{id} is on this branch already"));
                }
                if let Some(parent) = given(Key::Parent) {
                    let known = commit.parents.iter().any(|&p| chart.commits.get(p).is_some_and(|p| p.id == parent));
                    if !known {
                        return Err(format!("{parent} is no parent of {id}"));
                    }
                }
                let tags: Vec<(Key, String)> = attributes.into_iter().filter(|(key, _)| *key == Key::Tag).collect();
                self.commit(chart, &tags, Vec::new(), Some(picked))?;
                problem.map_or(Ok(()), Err)
            }
            _ => Err(format!("{word} is not something a git graph does")),
        }
    }

    /// Adds a commit on the current branch, after its head and with `merged` merged into it.
    fn commit(
        &mut self,
        chart: &mut GitGraph,
        attributes: &[(Key, String)],
        merged: Vec<usize>,
        picked: Option<usize>,
    ) -> Result<(), String> {
        if chart.commits.len() >= MOST {
            return self.too_many(false, format!("only the first {MOST} commits are drawn"));
        }
        let index = chart.commits.len();
        let mark = match (merged.is_empty(), picked) {
            (_, Some(_)) => Mark::Pick,
            (false, None) => Mark::Merge,
            (true, None) => Mark::Normal,
        };
        let head = chart.branches.get(self.current).and_then(|branch| branch.head);
        // A cherry-pick is the commit it copies, primed, as books on git write it.
        let primed = picked.and_then(|source| chart.commits.get(source)).map(|source| format!("{}'", source.id));
        let (id, named) = match primed.filter(|id| !self.ids.contains_key(id)) {
            Some(id) => (id, Named::Copied),
            None => (made_up(index), Named::Nowhere),
        };
        let mut commit = Commit {
            id,
            named,
            branch: self.current,
            parents: head.into_iter().chain(merged).collect(),
            picked,
            tags: Vec::new(),
            message: String::new(),
            mark,
        };
        let mut problem = None;
        for (key, value) in attributes {
            match key {
                Key::Id if !value.is_empty() => {
                    if self.ids.contains_key(value) {
                        problem.get_or_insert_with(|| format!("there is a commit {value} already"));
                    }
                    (commit.id, commit.named) = (value.clone(), Named::Written);
                }
                Key::Tag if !value.is_empty() => commit.tags.push(value.clone()),
                Key::Type => match kind(value) {
                    Some(given) => commit.mark = given,
                    None => _ = problem.get_or_insert_with(|| format!("{value} is no type of commit")),
                },
                Key::Msg => commit.message.clone_from(value),
                _ => {}
            }
        }
        self.ids.entry(commit.id.clone()).or_insert(index);
        chart.commits.push(commit);
        if let Some(branch) = chart.branches.get_mut(self.current) {
            branch.head = Some(index);
        }
        problem.map_or(Ok(()), Err)
    }

    /// Says once that there are more branches (`branches`) or commits than are drawn.
    fn too_many(&mut self, branches: bool, problem: String) -> Result<(), String> {
        let said = if branches { &mut self.said.1 } else { &mut self.said.0 };
        if std::mem::replace(said, true) { Ok(()) } else { Err(problem) }
    }
}

/// The branch with this name.
fn branch(chart: &GitGraph, name: &str) -> Result<usize, String> {
    chart.branches.iter().position(|branch| branch.name == name).ok_or_else(|| format!("there is no branch {name}"))
}

/// Whether `target` is `from` or comes before it.
fn reaches(chart: &GitGraph, from: usize, target: usize) -> bool {
    let (mut seen, mut next) = (HashSet::new(), vec![from]);
    while let Some(at) = next.pop() {
        if at == target {
            return true;
        }
        if seen.insert(at) {
            next.extend(chart.commits.get(at).map(|commit| commit.parents.clone()).unwrap_or_default());
        }
    }
    false
}

/// A line drawn from one commit to another, and the lane whose colour it takes.
#[derive(Debug, Clone, PartialEq)]
struct Link {
    points: Vec<Point>,
    lane: usize,
}

/// Where everything stands: `u` runs along the commits, `v` across the lanes.
#[derive(Debug)]
struct Frame {
    way: Way,
    /// Between one commit and the next.
    step: f32,
    /// Each lane's place across.
    lanes: Vec<f32>,
    /// Each branch's lane, if it has commits.
    rows: Vec<Option<usize>>,
}

impl Frame {
    /// The point at `u` along and `v` across.
    fn point(&self, u: f32, v: f32) -> Point {
        match self.way {
            Way::Right => Point::new(u, v),
            Way::Down => Point::new(v, u),
            Way::Up => Point::new(v, -u),
        }
    }

    /// How far along the commit at `index` is.
    fn u(&self, index: usize) -> f32 {
        index as f32 * self.step
    }

    /// The lane of `branch`, and where it lies across.
    fn lane(&self, branch: usize) -> Option<(usize, f32)> {
        let lane = (*self.rows.get(branch)?)?;
        Some((lane, *self.lanes.get(lane)?))
    }

    /// How far along a line turns that stands beside the commit `near`, towards `far`.
    fn turn(&self, (near, far): (usize, usize)) -> f32 {
        let toward = if far < near { -1.0 } else { 1.0 };
        self.u(near) + toward * self.step * TURN
    }

    /// Where the commit at `index`, on `branch`, stands.
    fn at(&self, index: usize, branch: usize) -> Option<Point> {
        let (_, v) = self.lane(branch)?;
        Some(self.point(self.u(index), v))
    }
}

/// A line through `points`, which turn at right angles, its turns rounded by `radius`.
fn bend(points: &[Point], radius: f32) -> Vec<Point> {
    let Some(&first) = points.first() else { return Vec::new() };
    let mut chain = vec![first];
    let straight = |chain: &mut Vec<Point>, to: Point| {
        let from = chain.last().copied().unwrap_or(to);
        chain.extend([from.toward(to, 1.0 / 3.0), from.toward(to, 2.0 / 3.0), to]);
    };
    for corner in points.windows(3) {
        let [before, at, after] = [corner[0], corner[1], corner[2]];
        let (into, out) = (at.distance(before), at.distance(after));
        let radius = radius.min(into * 0.5).min(out * 0.5);
        if radius < 0.5 {
            straight(&mut chain, at);
            continue;
        }
        let (enter, leave) = (at.toward(before, radius / into), at.toward(after, radius / out));
        straight(&mut chain, enter);
        // A quarter circle, as near as a cubic curve comes.
        chain.extend([enter.toward(at, 0.5523), leave.toward(at, 0.5523), leave]);
    }
    if let Some(&last) = points.last().filter(|_| points.len() > 1) {
        straight(&mut chain, last);
    }
    let mut out = Scene::curve(&chain);
    out.dedup_by(|a, b| a.distance(*b) < 0.01);
    out
}

/// A commit's words, measured: its id, and its tags with how wide each is.
#[derive(Debug, Clone, Default)]
struct Words {
    id: String,
    id_w: f32,
    tags: Vec<(String, f32)>,
    /// The widest of its tags.
    tag_w: f32,
}

/// `text`'s first line, cut short with an ellipsis where it is wider than `widest`.
fn clip(measure: &dyn Measure, text: &str, font: Font, widest: f32) -> String {
    let text = text.lines().next().unwrap_or_default();
    if measure.text(text, font, None).0 <= widest {
        return text.to_owned();
    }
    let mut chars: Vec<char> = text.chars().take(200).collect();
    while !chars.is_empty() {
        chars.pop();
        let cut = format!("{}…", chars.iter().collect::<String>().trim_end());
        if measure.text(&cut, font, None).0 <= widest {
            return cut;
        }
    }
    "…".to_owned()
}

/// How wide a tag with these words is, as [`tag`] draws it.
fn tag_width(measure: &dyn Measure, text: &str) -> f32 {
    (measure.text(text, Font::SMALL, None).0 + POINT + 13.0).ceil()
}

/// A tag: a box with a pointed left end and a hole, its words in it.
fn tag(scene: &mut Scene, rect: Rect, text: &str) {
    let (mid, round) = (rect.y + rect.h * 0.5, 4.0);
    let mut points = vec![Point::new(rect.x, mid), Point::new(rect.x + POINT, rect.y)];
    let corners = [(rect.right() - round, rect.y + round, 3.0), (rect.right() - round, rect.bottom() - round, 0.0)];
    for (x, y, quarter) in corners {
        for step in 0..=4 {
            let angle = (quarter + step as f32 / 4.0) * std::f32::consts::FRAC_PI_2;
            points.push(Point::new(x + round * angle.cos(), y + round * angle.sin()));
        }
    }
    points.push(Point::new(rect.x + POINT, rect.bottom()));
    scene.polygon(points, Role::Node, look::outline());
    scene.rect(Rect::around(Point::new(rect.x + POINT + 0.5, mid), (3.5, 3.5)), 1.75, Role::Canvas, look::outline());
    let at = Point::new(rect.x + POINT + 6.0, mid);
    scene.text_at(at, (Align::Start, Align::Middle), text, Font::SMALL, Role::Ink, None);
}

/// How wide a branch's name stands, as [`pill`] draws it.
fn pill_width(measure: &dyn Measure, name: &str) -> f32 {
    (measure.text(name, Font::SMALL, None).0 + 30.0).ceil()
}

/// A branch's name on a pill, its lane's colour in a dot before it.
fn pill(scene: &mut Scene, rect: Rect, name: &str, lane: usize) {
    scene.rect(rect, rect.h * 0.5, Role::Node, look::outline());
    let mid = rect.y + rect.h * 0.5;
    scene.rect(Rect::around(Point::new(rect.x + 11.0, mid), (7.0, 7.0)), 3.5, look::part(lane), Stroke::NONE);
    scene.text_at(Point::new(rect.x + 20.0, mid), (Align::Start, Align::Middle), name, Font::SMALL, Role::Ink, None);
}

/// A commit's mark at `at`, in its lane's colour.
fn draw_mark(scene: &mut Scene, at: Point, mark: Mark, lane: Role) {
    let canvas = Role::Canvas;
    let disc = |size: f32| Rect::around(at, (size, size));
    match mark {
        Mark::Normal => scene.rect(disc(2.0 * DOT), DOT, lane, Stroke::NONE),
        Mark::Highlight => {
            scene.rect(disc(2.0 * DOT + 3.0), 3.5, lane, Stroke::NONE);
            scene.rect(disc(5.0), 1.0, canvas, Stroke::NONE);
        }
        Mark::Reverse => {
            scene.rect(disc(2.0 * DOT), DOT, lane, Stroke::NONE);
            let cross = Stroke::new(canvas, 1.6);
            let arm = 2.6;
            scene.line(vec![Point::new(at.x - arm, at.y - arm), Point::new(at.x + arm, at.y + arm)], cross);
            scene.line(vec![Point::new(at.x - arm, at.y + arm), Point::new(at.x + arm, at.y - arm)], cross);
        }
        Mark::Merge | Mark::Pick => {
            scene.rect(disc(2.0 * DOT - LANE), DOT - LANE * 0.5, canvas, Stroke::new(lane, LANE));
            if mark == Mark::Merge {
                scene.rect(disc(5.0), 2.5, lane, Stroke::NONE);
            } else {
                for side in [-1.0, 1.0] {
                    let cherry = Rect::around(Point::new(at.x + side * 1.9, at.y), (3.2, 3.2));
                    scene.rect(cherry, 1.6, lane, Stroke::NONE);
                }
            }
        }
    }
}

impl GitGraph {
    /// Each branch's lane: the main branch first, then those `order:` places, then the others
    /// as they were made. A branch with no commits has none.
    fn rows(&self) -> Vec<Option<usize>> {
        let used: HashSet<usize> = self.commits.iter().map(|commit| commit.branch).collect();
        let mut order: Vec<usize> = (0..self.branches.len()).filter(|branch| used.contains(branch)).collect();
        order.sort_by_key(|&branch| {
            let given = self.branches.get(branch).and_then(|branch| branch.order);
            (branch != 0, given.is_none(), given.unwrap_or(0), branch)
        });
        let mut rows = vec![None; self.branches.len()];
        for (lane, branch) in order.into_iter().enumerate() {
            rows[branch] = Some(lane);
        }
        rows
    }

    /// Where the line to the commit at `index` from the branch it grew out of turns, if it
    /// grew out of another: its parent, and the commit the turn stands beside (`near`) with the
    /// one on its other side. It turns just before the commit when the lane it leaves has
    /// nothing between, so that a lane starts where its work does; else just after the parent.
    fn fork(&self, index: usize) -> Option<(usize, (usize, usize))> {
        let commit = self.commits.get(index)?;
        let parent = *commit.parents.first()?;
        let from = self.commits.get(parent)?.branch;
        if from == commit.branch {
            return None;
        }
        let between = self.commits.get(parent + 1..index).unwrap_or_default();
        if between.iter().any(|other| other.branch == from) {
            Some((parent, (parent, parent + 1)))
        } else {
            Some((parent, (index, index.saturating_sub(1))))
        }
    }

    /// The lines between lanes: where a branch leaves the one it grew from, and where it is
    /// merged into another. Each turns between two commits, near one of them, so that it runs
    /// through no commit and past no commit's words.
    fn links(&self, frame: &Frame) -> Vec<Link> {
        let mut links = Vec::new();
        let radius = |a: f32, b: f32| BEND.min(frame.step * 0.2).min((a - b).abs() * 0.5);
        for (index, commit) in self.commits.iter().enumerate() {
            let Some((lane, v)) = frame.lane(commit.branch) else { continue };
            let u = frame.u(index);
            let from = |parent: usize| {
                let branch = self.commits.get(parent)?.branch;
                frame.lane(branch).map(|(lane, v)| (lane, v, frame.u(parent)))
            };
            if let Some((parent, turn)) = self.fork(index)
                && let Some((_, pv, pu)) = from(parent)
            {
                let turn = frame.turn(turn);
                let corners = [frame.point(pu, pv), frame.point(turn, pv), frame.point(turn, v), frame.point(u, v)];
                links.push(Link { points: bend(&corners, radius(pv, v)), lane });
            }
            if let Some((from_lane, pv, pu)) = commit.parents.get(1).and_then(|&p| from(p)) {
                let turn = frame.turn((index, index.saturating_sub(1)));
                let corners = [frame.point(pu, pv), frame.point(turn, pv), frame.point(turn, v), frame.point(u, v)];
                links.push(Link { points: bend(&corners, radius(pv, v)), lane: from_lane });
            }
        }
        links
    }

    /// The lines from a commit to where it was cherry-picked. Each leaves and arrives across the
    /// lanes, so that it runs along none, and ends short of what stands at a commit on that
    /// side (`room`: how far its mark and words reach before and after it across), its middle
    /// on one of `middles`: the places across where nothing stands between two lanes.
    fn picks(&self, frame: &Frame, room: &[(f32, f32)], middles: &[f32]) -> Vec<Link> {
        let mut out = Vec::new();
        for (index, commit) in self.commits.iter().enumerate() {
            let Some(source) = commit.picked else { continue };
            let Some(from) = self.commits.get(source) else { continue };
            let (Some((lane, va)), Some((_, vb))) = (frame.lane(from.branch), frame.lane(commit.branch)) else {
                continue;
            };
            let toward = (vb - va).signum();
            let reach =
                |at: usize, after: bool| room.get(at).map_or(DOT, |room| if after { room.1 } else { room.0 }) + 3.0;
            let (mut ra, mut rb) = (reach(source, toward > 0.0), reach(index, toward < 0.0));
            if (vb - va).abs() - ra - rb < 12.0 {
                (ra, rb) = (DOT + 3.0, DOT + 3.0);
            }
            let (ua, ub) = (frame.u(source), frame.u(index));
            let (va, vb) = (va + toward * ra, vb - toward * rb);
            // Its middle runs where there is room between two lanes, never along one.
            let (low, high) = (va.min(vb), va.max(vb));
            let half = f32::midpoint(va, vb);
            let middle = middles
                .iter()
                .copied()
                .filter(|gap| (low..=high).contains(gap))
                .min_by(|a, b| (a - half).abs().total_cmp(&(b - half).abs()))
                .unwrap_or(half);
            let points = Scene::curve(&[
                frame.point(ua, va),
                frame.point(ua, middle),
                frame.point(ub, middle),
                frame.point(ub, vb),
            ]);
            if toward != 0.0 && points.len() >= 2 {
                out.push(Link { points, lane });
            }
        }
        out
    }

    /// The lanes, the lines between them and the commits' marks.
    fn draw_graph(&self, scene: &mut Scene, frame: &Frame, room: &[(f32, f32)], middles: &[f32]) {
        for link in self.picks(frame, room, middles) {
            let stroke = Stroke::new(look::part(link.lane), 1.25).dashed(Dash::Dashed);
            scene.arrow(link.points, stroke, (Head::None, Head::Arrow));
        }
        for link in self.links(frame) {
            scene.line(link.points, Stroke::new(look::part(link.lane), LANE));
        }
        for branch in 0..self.branches.len() {
            let Some((lane, v)) = frame.lane(branch) else { continue };
            let mut own = self.commits.iter().enumerate().filter(|(_, commit)| commit.branch == branch);
            let Some((first, _)) = own.next() else { continue };
            let last = own.next_back().map_or(first, |(last, _)| last);
            if last > first {
                let along = vec![frame.point(frame.u(first), v), frame.point(frame.u(last), v)];
                scene.line(along, Stroke::new(look::part(lane), LANE));
            }
        }
        for (index, commit) in self.commits.iter().enumerate() {
            if let (Some(at), Some((lane, _))) = (frame.at(index, commit.branch), frame.lane(commit.branch)) {
                draw_mark(scene, at, commit.mark, look::part(lane));
            }
        }
    }

    /// Where each branch's lane starts along: at its first commit, or where it turned off another.
    fn starts(&self, frame: &Frame) -> Vec<Option<f32>> {
        let mut starts = vec![None; self.branches.len()];
        for (index, commit) in self.commits.iter().enumerate() {
            let Some(start) = starts.get_mut(commit.branch) else { continue };
            if start.is_none() {
                *start = Some(self.fork(index).map_or(frame.u(index), |(_, turn)| frame.turn(turn)));
            }
        }
        starts
    }

    /// Each commit's words, measured.
    fn words(&self, measure: &dyn Measure) -> Vec<Words> {
        self.commits
            .iter()
            .map(|commit| {
                let id = match commit.named {
                    Named::Nowhere => String::new(),
                    Named::Written | Named::Copied => clip(measure, &commit.id, ID, WIDEST),
                };
                let tags: Vec<(String, f32)> = commit
                    .tags
                    .iter()
                    .take(TAGS)
                    .map(|tag| {
                        let text = clip(measure, tag, Font::SMALL, WIDEST - POINT - 13.0);
                        let width = tag_width(measure, &text);
                        (text, width)
                    })
                    .collect();
                let tag_w = tags.iter().map(|(_, width)| *width).fold(0.0, f32::max);
                Words { id_w: measure.text(&id, ID, None).0, id, tags, tag_w }
            })
            .collect()
    }

    /// Laid out left to right.
    fn across(&self, measure: &dyn Measure, rows: Vec<Option<usize>>) -> Scene {
        let words = self.words(measure);
        let lanes = rows.iter().flatten().count();
        let id_h = measure.text("0", ID, None).1;
        // Over a commit its tags, under it its id.
        let room: Vec<(f32, f32)> = words
            .iter()
            .map(|words| {
                let id = if words.id.is_empty() { 0.0 } else { id_h };
                (DOT + NEAR + words.tags.len() as f32 * (TAG_H + 4.0), DOT + NEAR + id)
            })
            .collect();
        // What the words of each lane reach over and under it.
        let mut reach = vec![(0.0_f32, 0.0_f32); lanes];
        for (commit, room) in self.commits.iter().zip(&room) {
            if let Some(reach) = rows.get(commit.branch).copied().flatten().and_then(|lane| reach.get_mut(lane)) {
                *reach = (reach.0.max(room.0), reach.1.max(room.1));
            }
        }
        // Between lanes: a lane's ids under it, and the next one's tags over it.
        let gap = reach.windows(2).map(|pair| pair[0].1 + 10.0 + pair[1].0).fold(GAP.0, f32::max);
        let gap = (gap / 4.0).ceil() * 4.0;
        let step = self.step_across(&words, &rows);
        let frame = Frame { way: Way::Right, step, lanes: (0..lanes).map(|lane| lane as f32 * gap).collect(), rows };
        let mut scene = Scene::default();
        // The names, left of the lanes, and a guide from each to where its lane starts.
        let first = words.first().map_or(0.0, |words| words.id_w.max(words.tag_w) * 0.5);
        let names = -(first.max(DOT) + 20.0);
        let widest = self.branches.iter().map(|branch| pill_width(measure, &branch.name)).fold(0.0, f32::max);
        let left = (names - widest).floor();
        for (branch, (named, start)) in self.branches.iter().zip(self.starts(&frame)).enumerate() {
            let (Some((lane, v)), Some(start)) = (frame.lane(branch), start) else { continue };
            let width = pill_width(measure, &named.name);
            pill(&mut scene, Rect::new(left, (v - PILL_H * 0.5).round(), width, PILL_H), &named.name, lane);
            if start > STEP.0 * 0.5 {
                let guide = vec![Point::new(left + width + 6.0, v), Point::new(start - 8.0, v)];
                scene.line(guide, look::guide().dashed(Dash::Dotted));
            }
        }
        // Between two lanes, the middle of what the ids of one and the tags of the other leave.
        let middles: Vec<f32> = frame
            .lanes
            .windows(2)
            .zip(reach.windows(2))
            .map(|(lanes, reach)| (lanes[0] + reach[0].1 + lanes[1] - reach[1].0) * 0.5)
            .collect();
        self.draw_graph(&mut scene, &frame, &room, &middles);
        for (index, (commit, words)) in self.commits.iter().zip(&words).enumerate() {
            let Some(at) = frame.at(index, commit.branch) else { continue };
            let ink = match (commit.mark, commit.named) {
                (Mark::Highlight, _) => Role::Ink,
                (_, Named::Written) => Role::Muted,
                (_, Named::Copied | Named::Nowhere) => Role::Faint,
            };
            scene.text_at(Point::new(at.x, at.y + DOT + NEAR), (Align::Middle, Align::Start), &words.id, ID, ink, None);
            let mut bottom = at.y - DOT - NEAR;
            for (text, width) in &words.tags {
                tag(&mut scene, Rect::new((at.x - width * 0.5).round(), bottom - TAG_H, *width, TAG_H), text);
                bottom -= TAG_H + 4.0;
            }
        }
        scene
    }

    /// How far apart commits stand left to right: so far that no two ids or tags on one lane
    /// touch, and that no line turning between lanes runs through a commit's words.
    fn step_across(&self, words: &[Words], rows: &[Option<usize>]) -> f32 {
        let mut step = STEP.0;
        let lane = |index: usize| self.commits.get(index).and_then(|commit| rows.get(commit.branch).copied().flatten());
        let mut last: Vec<Option<usize>> = vec![None; self.branches.len()];
        for (index, commit) in self.commits.iter().enumerate() {
            let Some(slot) = last.get_mut(commit.branch) else { continue };
            if let (Some(before), Some(now)) =
                (slot.and_then(|before| words.get(before).map(|w| (before, w))), words.get(index))
            {
                let apart = (index - before.0).max(1) as f32;
                step = step.max((f32::midpoint(before.1.id_w, now.id_w) + 12.0) / apart);
                if before.1.tag_w > 0.0 && now.tag_w > 0.0 {
                    step = step.max((f32::midpoint(before.1.tag_w, now.tag_w) + 8.0) / apart);
                }
            }
            *slot = Some(index);
        }
        // A line that turns between two lanes, beside the commits it passes.
        let mut turns = Vec::new();
        for (index, commit) in self.commits.iter().enumerate() {
            let here = lane(index);
            if let Some((p, (near, far))) = self.fork(index) {
                turns.push((near, far, lane(p), here));
            }
            if let Some(&p) = commit.parents.get(1) {
                turns.push((index, index.saturating_sub(1), lane(p), here));
            }
        }
        for (near, far, a, b) in turns {
            let (Some(a), Some(b)) = (a, b) else { continue };
            if a == b {
                continue;
            }
            let (low, high) = (a.min(b), a.max(b));
            for (index, share) in [(near, TURN), (far, 1.0 - TURN)] {
                let (Some(row), Some(words)) = (lane(index), words.get(index)) else { continue };
                // Its id lies under its lane, its tags over it.
                if (low..high).contains(&row) {
                    step = step.max((words.id_w * 0.5 + CLEAR) / share);
                }
                if row > low && row <= high && words.tag_w > 0.0 {
                    step = step.max((words.tag_w * 0.5 + CLEAR) / share);
                }
            }
        }
        (step.min(400.0) / 4.0).ceil() * 4.0
    }

    /// Laid out top to bottom, or bottom to top: the lanes under their names, and each commit's
    /// id, tags and message in a column beside them.
    fn down(&self, measure: &dyn Measure, rows: Vec<Option<usize>>) -> Scene {
        let words = self.words(measure);
        let mut by_lane: Vec<(usize, f32)> = self
            .branches
            .iter()
            .enumerate()
            .filter_map(|(branch, named)| {
                Some((rows.get(branch).copied().flatten()?, pill_width(measure, &named.name)))
            })
            .collect();
        by_lane.sort_by_key(|(lane, _)| *lane);
        let mut gap = GAP.1;
        for pair in by_lane.windows(2) {
            gap = gap.max(f32::midpoint(pair[0].1, pair[1].1) + 8.0);
        }
        let gap = (gap / 4.0).ceil() * 4.0;
        let lanes = by_lane.len();
        let frame =
            Frame { way: self.way, step: STEP.1, lanes: (0..lanes).map(|lane| lane as f32 * gap).collect(), rows };
        let mut scene = Scene::default();
        // The names over the lanes (under them, bottom to top), and a guide on to where each starts.
        let head = -(PILL_H * 0.5 + 20.0);
        for (branch, (named, start)) in self.branches.iter().zip(self.starts(&frame)).enumerate() {
            let (Some((lane, v)), Some(start)) = (frame.lane(branch), start) else { continue };
            let width = pill_width(measure, &named.name);
            let at = frame.point(head, v);
            let rect = Rect::around(at, (width, PILL_H));
            pill(&mut scene, Rect::new(rect.x.round(), rect.y.round(), width, PILL_H), &named.name, lane);
            let (from, to) = (head + PILL_H * 0.5 + 6.0, start - 8.0);
            if to - from > 12.0 {
                scene.line(vec![frame.point(from, v), frame.point(to, v)], look::guide().dashed(Dash::Dotted));
            }
        }
        let middles: Vec<f32> = frame.lanes.windows(2).map(|pair| f32::midpoint(pair[0], pair[1])).collect();
        self.draw_graph(&mut scene, &frame, &[], &middles);
        // Beside the lanes: the ids in a column, then the tags and the message.
        let side = (lanes.saturating_sub(1) as f32 * gap + DOT + 22.0).round();
        let ids = words.iter().map(|words| words.id_w).fold(0.0, f32::max).ceil();
        for (index, (commit, words)) in self.commits.iter().zip(&words).enumerate() {
            let y = frame.point(frame.u(index), 0.0).y;
            let ink = match (commit.mark, commit.named) {
                (Mark::Highlight, _) => Role::Ink,
                (_, Named::Written) => Role::Muted,
                (_, Named::Copied | Named::Nowhere) => Role::Faint,
            };
            scene.text_at(Point::new(side, y), (Align::Start, Align::Middle), &words.id, ID, ink, None);
            let mut x = if ids > 0.0 { side + ids + 14.0 } else { side };
            for (text, width) in &words.tags {
                tag(&mut scene, Rect::new(x, (y - TAG_H * 0.5).round(), *width, TAG_H), text);
                x += width + 6.0;
            }
            if !commit.message.is_empty() {
                let message = clip(measure, &commit.message, Font::LABEL, MESSAGE);
                let ink = if commit.mark == Mark::Reverse { Role::Muted } else { Role::Ink };
                scene.text_at(Point::new(x + 2.0, y), (Align::Start, Align::Middle), message, Font::LABEL, ink, None);
            }
        }
        scene
    }
}

impl Chart for GitGraph {
    fn layout(&self, measure: &dyn Measure, _: f32) -> Scene {
        if self.commits.is_empty() {
            return Scene::default();
        }
        let rows = self.rows();
        match self.way {
            Way::Right => self.across(measure, rows),
            Way::Down | Way::Up => self.down(measure, rows),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Item, Roughly};

    const SAMPLES: [&str; 6] = [
        include_str!("../samples/gitgraph-1-feature.mmd"),
        include_str!("../samples/gitgraph-2-gitflow.mmd"),
        include_str!("../samples/gitgraph-3-every.mmd"),
        include_str!("../samples/gitgraph-4-tiny.mmd"),
        include_str!("../samples/gitgraph-5-large.mmd"),
        include_str!("../samples/gitgraph-6-down.mmd"),
    ];

    fn parsed(text: &str) -> (GitGraph, Vec<crate::Problem>) {
        let (_, _, mut source) = crate::read(text).expect("a git graph");
        let chart = read(&mut source);
        (chart, source.problems)
    }

    fn ids(chart: &GitGraph) -> Vec<&str> {
        chart.commits.iter().map(|commit| commit.id.as_str()).collect()
    }

    #[test]
    fn a_commits_message_may_stand_by_itself() {
        let (chart, problems) = parsed("gitGraph\n commit \"fix it\" tag: \"v1\"");
        assert_eq!((problems, chart.commits[0].message.as_str()), (Vec::new(), "fix it"));
        let (_, problems) = parsed("\n\ngitGraph sideways\n commit");
        assert_eq!(problems[0].line, 3);
    }

    #[test]
    fn every_statement_is_read() {
        use Mark::{Highlight, Merge, Normal, Pick, Reverse};
        let (chart, problems) = parsed(SAMPLES[2]);
        assert_eq!(problems, []);
        assert_eq!(chart.way, Way::Right);
        assert_eq!(
            ids(&chart),
            ["a1", "a2", "p1", "p2", "x1", "p3", "p1'", "a3", "m1", chart.commits[9].id.as_str(), "x2"]
        );
        let marks: Vec<Mark> = chart.commits.iter().map(|commit| commit.mark).collect();
        assert_eq!(marks, [Normal, Highlight, Normal, Reverse, Normal, Normal, Pick, Normal, Merge, Highlight, Normal]);
        assert_eq!(chart.commits[0].message, "Start the API");
        assert_eq!(chart.commits[8].tags, ["v2.0", "stable"]);
        assert_eq!(chart.commits[6].tags, ["picked"]);
        assert_eq!(chart.commits[6].picked, Some(2));
        assert_eq!(chart.commits[8].parents, [7, 5], "a merge follows its branch, then what it merges");
        assert_eq!(chart.commits[4].parents, [3], "a branch grows from the head of the one it was made on");
        let names: Vec<(&str, Option<i64>)> = chart.branches.iter().map(|b| (b.name.as_str(), b.order)).collect();
        assert_eq!(names, [("main", None), ("payments", Some(2)), ("audit", Some(1))]);
        // `order:` puts audit before payments, under main.
        assert_eq!(chart.rows(), [Some(0), Some(2), Some(1)]);
        // Written every way it may be.
        let (chart, problems) = parsed(
            "gitGraph BT:\n commit id:\"one\" tag:'v1' msg: \"Hello <b>there</b>\";\n commit type : REVERSE id : two\n \
             branch \"feat/x y\"\n switch \"feat/x y\"\n commit\n checkout main\n merge \"feat/x y\" type: HIGHLIGHT tag: done",
        );
        assert_eq!(problems, []);
        assert_eq!((chart.way, &chart.commits[0].message[..]), (Way::Up, "Hello there"));
        assert_eq!((&chart.commits[1].id[..], chart.commits[1].mark), ("two", Mark::Reverse));
        assert_eq!((chart.commits[3].mark, &chart.commits[3].tags[..]), (Mark::Highlight, &["done".to_owned()][..]));
        for (header, expected) in [
            ("", Some(Way::Right)),
            ("LR:", Some(Way::Right)),
            ("TB:", Some(Way::Down)),
            ("BT", Some(Way::Up)),
            ("RL:", None),
        ] {
            assert_eq!(way(header), expected, "{header}");
        }
    }

    #[test]
    fn made_up_ids_are_short_the_same_each_time_and_apart() {
        let all: Vec<String> = (0..MOST).map(made_up).collect();
        assert!(all.iter().all(|id| id.len() == 7 && id.chars().all(|c| c.is_ascii_hexdigit())));
        assert_eq!(all.iter().collect::<HashSet<_>>().len(), MOST);
        assert_eq!(ids(&parsed("gitGraph\n commit\n commit").0), ids(&parsed("gitGraph\n commit\n commit").0));
    }

    #[test]
    fn what_git_would_refuse_is_said_and_the_rest_drawn() {
        let (chart, problems) = parsed(
            "gitGraph\n commit id: \"a\"\n checkout nowhere\n merge nowhere\n merge main\n branch dev\n branch dev\n \
             commit id: \"b\"\n cherry-pick id: \"b\"\n cherry-pick id: \"zzz\"\n checkout main\n merge dev\n merge dev\n \
             commit id: \"a\"\n commit type: SIDEWAYS\n push origin\n commit id: \"never closed\n commit colour: red\n \
             branch empty\n checkout main\n merge empty\n branch x order: soon\n cherry-pick id: \"b\" parent: \"zzz\"",
        );
        let lines: Vec<usize> = problems.iter().map(|problem| problem.line).collect();
        assert_eq!(lines, [3, 4, 5, 7, 9, 10, 13, 14, 15, 16, 17, 18, 21, 22, 23], "{problems:?}");
        assert!(problems[0].text.contains("no branch nowhere"));
        assert!(problems[2].text.contains("into itself"));
        assert!(problems[6].text.contains("nothing that main has not"));
        // What made sense is still there: a, b, the merge, the second a, the commit of no known type, and the colourful one.
        assert_eq!(chart.commits.len(), 6);
        assert_eq!(chart.branches.len(), 3);
        assert!(chart.layout(&Roughly, 800.0).items.len() > 8);
    }

    #[test]
    fn hostile_text_never_breaks_it() {
        let many = "gitGraph\n".to_owned() + &" commit\n".repeat(5000);
        let (chart, problems) = parsed(&many);
        assert_eq!((chart.commits.len(), problems.len()), (MOST, 1));
        let branches =
            (0..100).fold("gitGraph\n commit\n".to_owned(), |text, n| text + &format!(" branch b{n}\n commit\n"));
        let (chart, problems) = parsed(&branches);
        assert_eq!((chart.branches.len(), problems.len()), (BRANCHES, 1));
        let scene = chart.layout(&Roughly, 800.0);
        assert!(scene.width.is_finite() && scene.height.is_finite());
        for odd in [
            "gitGraph",
            "gitGraph\n commit tag:",
            "gitGraph\n commit :",
            "gitGraph\n : : :",
            "gitGraph\n commit id: \"\" tag: \"\"",
            "gitGraph\n branch",
            "gitGraph\n branch \"\"",
            "gitGraph\n merge",
            "gitGraph\n cherry-pick",
            "gitGraph\n commit\n branch b order: 99999999999999999999999",
            "gitGraph\n commit\n branch b order: -9223372036854775808\n commit",
            "gitGraph\n commit id: \"🌳 ünïcödé \u{202e} right to left\" tag: \"ทดสอบ\"",
            "gitGraph TB:\n commit msg: \"a very long message that goes on and on and on and on and on and on and on and on\"",
        ] {
            let (chart, _) = parsed(odd);
            let scene = chart.layout(&Roughly, 800.0);
            assert!(scene.width.is_finite() && scene.height.is_finite(), "{odd}");
        }
        let long = format!("gitGraph\n commit id: \"{}\" tag: \"{}\"\n commit", "x".repeat(3000), "y".repeat(3000));
        let scene = parsed(&long).0.layout(&Roughly, 800.0);
        let widest = scene.word_boxes().into_iter().map(|(_, rect)| rect.w).fold(0.0, f32::max);
        assert!(widest <= WIDEST + 1.0, "{widest}");
    }

    #[test]
    fn nothing_overlaps_and_lines_pass_through_no_commit() {
        for (text, turned) in SAMPLES
            .iter()
            .flat_map(|text| [(text.to_string(), false), (text.replacen("gitGraph", "gitGraph TB:", 1), true)])
        {
            let text = if turned {
                text.replace("gitGraph TB: LR:", "gitGraph TB:").replace("gitGraph TB: TB:", "gitGraph TB:")
            } else {
                text
            };
            let (chart, problems) = parsed(&text);
            assert_eq!(problems, [], "{text}");
            let scene = chart.layout(&Roughly, 800.0);
            let all = scene.bounds(&Roughly).unwrap();
            assert!(all.w.is_finite() && all.h.is_finite());
            // No words touch other words.
            let placed = scene.word_boxes();
            for (index, (one, a)) in placed.iter().enumerate() {
                for (other, b) in &placed[index + 1..] {
                    assert!(!a.grown(-0.5).overlaps(b.grown(-0.5)), "{one:?} {a:?} and {other:?} {b:?}");
                }
            }
            // Lines between lanes keep off every commit but the two they join.
            let rows = chart.rows();
            let frame =
                Frame { way: chart.way, step: 60.0, lanes: (0..8).map(|lane| lane as f32 * 52.0).collect(), rows };
            let dots: Vec<Point> =
                chart.commits.iter().enumerate().filter_map(|(index, c)| frame.at(index, c.branch)).collect();
            for link in chart.links(&frame) {
                let (Some(&first), Some(&last)) = (link.points.first(), link.points.last()) else { continue };
                for dot in &dots {
                    if dot.distance(first) < 0.5 || dot.distance(last) < 0.5 {
                        continue;
                    }
                    let near = link.points.iter().map(|point| point.distance(*dot)).fold(f32::MAX, f32::min);
                    assert!(near > DOT, "a line through the commit at {dot:?}");
                }
            }
        }
    }

    #[test]
    fn ids_and_tags_stand_clear_of_the_lines_that_turn() {
        let chart = parsed(SAMPLES[1]).0;
        let scene = chart.layout(&Roughly, 800.0);
        let lines: Vec<&Vec<Point>> = scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Line { points, stroke } if (stroke.width - LANE).abs() < 0.01 && stroke.dash == Dash::Solid => {
                    Some(points)
                }
                _ => None,
            })
            .collect();
        for (text, rect) in scene.word_boxes() {
            for line in &lines {
                for pair in line.windows(2) {
                    let upright = (pair[0].x - pair[1].x).abs() < 0.01;
                    let x = pair[0].x;
                    let (top, bottom) = (pair[0].y.min(pair[1].y), pair[0].y.max(pair[1].y));
                    let hit = upright && x > rect.x && x < rect.right() && top < rect.bottom() && bottom > rect.y;
                    assert!(!hit, "a line runs through {text:?}");
                }
            }
        }
    }
}
