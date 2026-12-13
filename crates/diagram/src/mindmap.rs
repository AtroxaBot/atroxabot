//! Mind maps (`mindmap`): one idea in the middle and the ideas branching from it, a line deeper
//! than the one before it being its child.
//!
//! What is read: one idea per line, its parent the nearest line above it that is set in less
//! (Mermaid's rule, which also takes uneven indentation); the first is the root. An idea's shape
//! from the brackets around its words, as in a flowchart: `id[square]`, `id(rounded)`,
//! `id((circle))`, `id))bang((`, `id)cloud(`, `id{{hexagon}}`, and plain words for the default.
//! Markdown strings (`` "`**bold** words`" ``) show their plain words, and may run over several lines. `::icon(…)` is passed over
//! (there are no icon fonts here) and `:::class` is read and passed over.
//!
//! How it is laid out: a tidy tree growing to both sides of the root, its first ideas dealt to
//! the right and the left so that both sides are about as tall, each idea's subtree taking the
//! height its leaves need and each idea level with the middle of its children. Each branch off
//! the root is one family, its lines in a paint of their own; the root is a pill, its children
//! boxes, and what is deeper plain words standing on their branch line, as in a mind map drawn
//! by hand, unless a shape was asked for.

use crate::look;
use crate::scene::{Align, Font, Item, Measure, Paint, Point, Rect, Role, Scene, Stroke};
use crate::text;
use crate::{Chart, Source};

/// The most ideas drawn.
const MOST: usize = 400;
/// The deepest an idea is drawn.
const DEEPEST: usize = 32;
/// The width plain words are wrapped at: under the root's children, and deeper.
const WORDS_WRAP: (f32, f32) = (180.0, 150.0);
/// Words in a circle wider than this are wrapped into more lines.
const CIRCLE_WRAP: f32 = 100.0;
/// Room around the root's words: across, and up and down.
const ROOT_PAD: (f32, f32) = (22.0, 12.0);
/// How far the line under plain words reaches past them, at each end.
const UNDER: f32 = 3.0;
/// Between plain words and the line they stand on.
const OVER_LINE: f32 = 3.0;
/// Between two ideas of one parent, deeper than the root's children.
const SIBLING_GAP: f32 = 8.0;
/// Between two of the root's children, each with its family.
const FAMILY_GAP: f32 = 20.0;
/// Between the root and its children, between those and theirs, and deeper: the least room
/// across that a branch is given.
const LEVEL_GAP: [f32; 3] = [56.0, 44.0, 36.0];
/// The most room across a branch is given, however far it has to reach up or down.
const LEVEL_GAP_MOST: f32 = 128.0;
/// How wide a branch is into the root's children, into theirs, and deeper.
const BRANCH_WIDTH: [f32; 3] = [2.0, 1.5, 1.0];

/// The outline an idea is drawn with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// No brackets: a box for the root's children, the root a pill, and words on their branch
    /// for anything deeper.
    Plain,
    Square,
    Rounded,
    Circle,
    Bang,
    Cloud,
    Hexagon,
}

/// An idea of the map.
#[derive(Debug, Clone, PartialEq)]
struct Idea {
    text: String,
    shape: Shape,
    depth: usize,
    children: Vec<usize>,
}

/// A mind map, read: its ideas, the root first, each after its parent.
#[derive(Debug, Default)]
struct Mindmap {
    ideas: Vec<Idea>,
}

/// Reads a mind map.
pub(crate) fn parse(source: &mut Source) -> Box<dyn Chart> {
    Box::new(read(source))
}

/// Reads a mind map, as itself.
fn read(source: &mut Source) -> Mindmap {
    let mut map = Mindmap::default();
    // The ideas the next line may belong to, with how far each is set in: the root first.
    let mut path: Vec<(usize, usize)> = Vec::new();
    // A line left out takes the lines set in under it along.
    let mut dropped: Option<usize> = None;
    let mut full = false;
    let lines = std::mem::take(&mut source.lines);
    for (line, text) in text::unbroken(&lines) {
        let said = text.trim();
        if said.starts_with("::icon(") || said.starts_with(":::") {
            continue;
        }
        if let Some(indent) = dropped {
            if line.indent > indent {
                continue;
            }
            dropped = None;
        }
        let (text, shape) = idea(said);
        let Some(&(root_indent, _)) = path.first() else {
            map.ideas.push(Idea { text, shape, depth: 0, children: Vec::new() });
            path.push((line.indent, 0));
            continue;
        };
        if line.indent <= root_indent {
            source.problem(line.number, format!("a mind map has one root: \"{}\" is left out", text::clip(&text)));
            dropped = Some(line.indent);
            continue;
        }
        while path.last().is_some_and(|&(indent, _)| indent >= line.indent) {
            path.pop();
        }
        let Some(&(_, parent)) = path.last() else { continue };
        let depth = map.ideas[parent].depth + 1;
        if depth > DEEPEST {
            source.problem(line.number, format!("only {DEEPEST} levels are drawn"));
            dropped = Some(line.indent);
            continue;
        }
        if map.ideas.len() >= MOST {
            if !full {
                source.problem(line.number, format!("only the first {MOST} ideas are drawn"));
                full = true;
            }
            continue;
        }
        map.ideas.push(Idea { text, shape, depth, children: Vec::new() });
        let index = map.ideas.len() - 1;
        map.ideas[parent].children.push(index);
        path.push((line.indent, index));
    }
    map
}

/// The brackets that open an idea's words, what closes them and the shape they stand for: the
/// longest first, as `((` is no `(`.
const BRACKETS: [(&str, &str, Shape); 6] = [
    ("((", "))", Shape::Circle),
    ("))", "((", Shape::Bang),
    ("{{", "}}", Shape::Hexagon),
    ("(", ")", Shape::Rounded),
    (")", "(", Shape::Cloud),
    ("[", "]", Shape::Square),
];

/// An idea's words and shape from its line: `id[words]` and the like, or plain words. A
/// `:::class` after it is passed over.
fn idea(line: &str) -> (String, Shape) {
    let line = match line.find(":::") {
        Some(at) if at > 0 => line[..at].trim_end(),
        _ => line,
    };
    for (at, _) in line.char_indices() {
        let rest = &line[at..];
        let Some(&(open, close, shape)) = BRACKETS.iter().find(|(open, ..)| rest.starts_with(open)) else { continue };
        // A name has no blanks: words with brackets in them are plain words.
        if line[..at].contains(char::is_whitespace) {
            break;
        }
        let inner = rest.strip_prefix(open).and_then(|inner| inner.strip_suffix(close));
        let quoted = inner.is_some_and(|inner| inner.trim_start().starts_with('"'));
        match inner {
            Some(inner) if quoted || !inner.contains(close) => return (text::label(inner), shape),
            _ => break,
        }
    }
    (text::label(line), Shape::Plain)
}

/// How an idea is drawn, from its shape and how deep it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    /// The root, filled solid.
    Root(Shape),
    /// A shape with its words inside.
    Shaped(Shape),
    /// Words standing on their branch line.
    Words,
}

/// An idea's size, where its lines meet it (down from its top), and its words' font and paint.
#[derive(Debug, Clone, Copy)]
struct Sized {
    look: Look,
    w: f32,
    h: f32,
    anchor: f32,
    font: Font,
    ink: Role,
    wrap: f32,
}

/// Which way from the root an idea grows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Right,
    Left,
}

impl Side {
    /// Across, the way it grows.
    fn sign(self) -> f32 {
        match self {
            Self::Right => 1.0,
            Self::Left => -1.0,
        }
    }
}

impl Mindmap {
    /// How each idea is drawn and how large it is.
    fn sizes(&self, measure: &dyn Measure) -> Vec<Sized> {
        self.ideas
            .iter()
            .map(|idea| {
                let look = match (idea.depth, idea.shape) {
                    (0, shape) => Look::Root(shape),
                    (1, Shape::Plain) => Look::Shaped(Shape::Square),
                    (_, Shape::Plain) => Look::Words,
                    (_, shape) => Look::Shaped(shape),
                };
                let (font, ink) = match idea.depth {
                    0 => (Font::STRONG, Role::OnSolid),
                    1 | 2 => (Font::LABEL, Role::Ink),
                    _ => (Font::LABEL, Role::Muted),
                };
                let mut wrap = match look {
                    Look::Words if idea.depth > 2 => WORDS_WRAP.1,
                    Look::Words => WORDS_WRAP.0,
                    _ => look::WRAP,
                };
                let (mut tw, mut th) = measure.text(&idea.text, font, Some(wrap));
                // Words in a circle are wrapped to stand about as tall as they are wide.
                if matches!(look, Look::Root(Shape::Circle) | Look::Shaped(Shape::Circle)) && tw > CIRCLE_WRAP {
                    wrap = (tw * 0.55).max(CIRCLE_WRAP).ceil();
                    (tw, th) = measure.text(&idea.text, font, Some(wrap));
                }
                let (tw, th) = (tw.max(1.0), th.max(1.0));
                let (w, h) = match look {
                    Look::Words => {
                        let h = (th + OVER_LINE).ceil();
                        return Sized { look, w: (tw + 2.0 * UNDER).ceil(), h: h + 2.0, anchor: h, font, ink, wrap };
                    }
                    Look::Root(Shape::Plain | Shape::Square | Shape::Rounded) => {
                        (tw + 2.0 * ROOT_PAD.0, th + 2.0 * ROOT_PAD.1)
                    }
                    Look::Root(shape) | Look::Shaped(shape) => shape.size(tw, th),
                };
                let (w, h) = (w.ceil(), h.ceil());
                Sized { look, w, h, anchor: (h * 0.5).round(), font, ink, wrap }
            })
            .collect()
    }

    /// Stacks `idea`'s subtree: sets where each of its children's lines meet them, down from
    /// where its own do, and gives how far the subtree reaches above and below that.
    fn stack(&self, idea: usize, sizes: &[Sized], offsets: &mut [f32]) -> (f32, f32) {
        let own = (sizes[idea].anchor, sizes[idea].h - sizes[idea].anchor);
        let children = &self.ideas[idea].children;
        if children.is_empty() {
            return own;
        }
        let (mid, bottom) = self.pile(children, sizes, offsets, SIBLING_GAP);
        (own.0.max(mid), own.1.max(bottom - mid))
    }

    /// Piles `ideas` (siblings) one under the other, `gap` apart, and sets each one's offset
    /// from the middle of the pile. Gives where the middle is and where the pile ends, down from
    /// its top.
    fn pile(&self, ideas: &[usize], sizes: &[Sized], offsets: &mut [f32], gap: f32) -> (f32, f32) {
        let mut y = 0.0;
        let (mut first, mut last) = (None, 0.0);
        for &child in ideas {
            let (above, below) = self.stack(child, sizes, offsets);
            let anchor = (y + above).round();
            offsets[child] = anchor;
            first.get_or_insert(anchor);
            last = anchor;
            y = anchor + below + gap;
        }
        let mid = f32::midpoint(first.unwrap_or(0.0), last).round();
        for &child in ideas {
            offsets[child] -= mid;
        }
        (mid, y - gap)
    }

    /// Deals the root's children to the two sides: the first ones, clockwise, to the right, so
    /// that the two sides are about as tall. Gives each side's children, top to bottom.
    fn deal(&self, sizes: &[Sized], offsets: &mut [f32]) -> (Vec<usize>, Vec<usize>) {
        let children = &self.ideas[0].children;
        let tall: Vec<f32> = children
            .iter()
            .map(|&child| {
                let (above, below) = self.stack(child, sizes, offsets);
                above + below + FAMILY_GAP
            })
            .collect();
        let total: f32 = tall.iter().sum();
        let mut best = (children.len(), f32::MAX);
        let mut right = 0.0;
        for split in 0..=children.len() {
            let differ = (right - (total - right)).abs();
            // The right side takes the first child, and the one that would tip the balance.
            if split > 0 && differ < best.1 - 0.5 {
                best = (split, differ);
            }
            right += tall.get(split).copied().unwrap_or(0.0);
        }
        let split = best.0.min(children.len());
        let right = children[..split].to_vec();
        // Clockwise: the left side is read from its bottom up.
        let left = children[split..].iter().rev().copied().collect();
        (right, left)
    }
}

impl Shape {
    /// How large an idea of this shape is around words `tw` by `th`.
    fn size(self, tw: f32, th: f32) -> (f32, f32) {
        let (w, h) = ((tw + 2.0 * look::PAD.0).max(look::SMALLEST.0), (th + 2.0 * look::PAD.1).max(34.0));
        match self {
            Self::Plain | Self::Square | Self::Rounded => (w, h),
            Self::Circle => {
                let across = tw.hypot(th) + 16.0;
                (across.max(h), across.max(h))
            }
            Self::Hexagon => (w + 24.0, h),
            Self::Cloud => (w + 30.0, h + 18.0),
            Self::Bang => (w + 36.0, h + 22.0),
        }
    }

    /// Draws the shape in `rect`.
    fn draw(self, scene: &mut Scene, rect: Rect, fill: Paint, stroke: Stroke) {
        match self {
            Self::Plain => scene.rect(rect, rect.h * 0.5, fill, stroke),
            Self::Square => scene.rect(rect, look::RADIUS, fill, stroke),
            Self::Rounded => scene.rect(rect, (rect.h * 0.36).min(16.0), fill, stroke),
            Self::Circle => scene.rect(rect, rect.w.min(rect.h) * 0.5, fill, stroke),
            Self::Hexagon => {
                let lean = 12.0_f32.min(rect.w * 0.25);
                let middle = rect.center().y;
                let points = [
                    (rect.x + lean, rect.y),
                    (rect.right() - lean, rect.y),
                    (rect.right(), middle),
                    (rect.right() - lean, rect.bottom()),
                    (rect.x + lean, rect.bottom()),
                    (rect.x, middle),
                ];
                scene.polygon(points.iter().map(|&(x, y)| Point::new(x, y)).collect(), fill, stroke);
            }
            Self::Cloud => cloud(scene, rect, fill, stroke),
            Self::Bang => bang(scene, rect, fill, stroke),
        }
    }
}

/// A point on the ellipse in `rect` shrunk by `inset`, `turn` of the way round from the right.
fn on_ellipse(rect: Rect, inset: (f32, f32), turn: f32) -> Point {
    let angle = turn * std::f32::consts::TAU;
    let center = rect.center();
    Point::new(center.x + angle.cos() * (rect.w * 0.5 - inset.0), center.y + angle.sin() * (rect.h * 0.5 - inset.1))
}

/// A cloud: round puffs on an ellipse, their middles joined by a shape that fills the inside.
/// Each puff is drawn first a little larger in the outline's paint and then in the fill, so that
/// only the outer edge of them all shows as the outline.
fn cloud(scene: &mut Scene, rect: Rect, fill: Paint, stroke: Stroke) {
    let puff = (rect.h * 0.3).clamp(8.0, 20.0);
    let inset = (puff, puff);
    let round = std::f32::consts::PI * (rect.w + rect.h - 4.0 * puff) * 0.5;
    let count = ((round / (puff * 1.3)).round() as usize).clamp(6, 24);
    let middles: Vec<Point> = (0..count).map(|n| on_ellipse(rect, inset, n as f32 / count as f32)).collect();
    let width = if stroke.paint.is_none() { 0.0 } else { stroke.width };
    for (paint, grow) in [(stroke.paint, width), (fill, 0.0)] {
        if paint.is_none() {
            continue;
        }
        for middle in &middles {
            let size = 2.0 * (puff + grow);
            scene.rect(Rect::around(*middle, (size, size)), puff + grow, paint, Stroke::NONE);
        }
    }
    scene.polygon(middles, fill, Stroke::NONE);
}

/// A bang: spikes all round an inner shape. Each spike is a triangle, drawn first grown by the
/// outline's width in its paint and then in the fill, so that only the outer edge shows.
fn bang(scene: &mut Scene, rect: Rect, fill: Paint, stroke: Stroke) {
    let depth = (rect.h * 0.16).clamp(5.0, 9.0);
    let round = std::f32::consts::PI * (rect.w + rect.h) * 0.5;
    let count = ((round / 20.0).round() as usize).clamp(10, 28);
    let tip = |n: usize| on_ellipse(rect, (0.0, 0.0), n as f32 / count as f32);
    let valley = |n: usize| on_ellipse(rect, (depth, depth), (n as f32 + 0.5) / count as f32);
    let spikes: Vec<[Point; 3]> = (0..count).map(|n| [valley((n + count - 1) % count), tip(n), valley(n)]).collect();
    let width = if stroke.paint.is_none() { 0.0 } else { stroke.width };
    if width > 0.0 {
        for spike in &spikes {
            scene.polygon(grown(spike, width), stroke.paint, Stroke::NONE);
        }
    }
    for spike in &spikes {
        scene.polygon(spike.to_vec(), fill, Stroke::NONE);
    }
    scene.polygon((0..count).map(valley).collect(), fill, Stroke::NONE);
}

/// A triangle grown by `by` on every side: the same triangle, larger about the middle of the
/// circle inside it.
fn grown(corners: &[Point; 3], by: f32) -> Vec<Point> {
    let [a, b, c] = *corners;
    let (la, lb, lc) = (b.distance(c), c.distance(a), a.distance(b));
    let around = la + lb + lc;
    let double_area = ((b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y)).abs();
    if around <= 0.0 || double_area <= 1e-3 {
        return corners.to_vec();
    }
    let inside = Point::new((la * a.x + lb * b.x + lc * c.x) / around, (la * a.y + lb * b.y + lc * c.y) / around);
    let scale = (double_area / around + by) / (double_area / around);
    corners.iter().map(|corner| inside.toward(*corner, scale)).collect()
}

/// Where an idea stands: across from its edge toward the root to its far edge, and down to
/// where its lines meet it.
#[derive(Debug, Clone, Copy, Default)]
struct Placed {
    near: f32,
    far: f32,
    anchor: f32,
}

impl Chart for Mindmap {
    fn layout(&self, measure: &dyn Measure, _: f32) -> Scene {
        if self.ideas.is_empty() {
            return Scene::default();
        }
        let sizes = self.sizes(measure);
        let count = self.ideas.len();
        // Down: where each idea's lines meet it, from its parent's.
        let mut offsets = vec![0.0; count];
        let (right, left) = self.deal(&sizes, &mut offsets);
        let mut side = vec![Side::Right; count];
        let mut placed = vec![Placed::default(); count];
        for (children, way) in [(&right, Side::Right), (&left, Side::Left)] {
            self.pile(children, &sizes, &mut offsets, FAMILY_GAP);
            for &child in children {
                side[child] = way;
            }
        }
        // Each idea comes after its parent, so a parent is placed before its children.
        let mut parent = vec![0; count];
        for (index, idea) in self.ideas.iter().enumerate() {
            for &child in &idea.children {
                parent[child] = index;
                if idea.depth > 0 {
                    side[child] = side[index];
                }
                placed[child].anchor = placed[index].anchor + offsets[child];
            }
        }
        // Across: each side's levels in columns, as far apart as their branches need to bend.
        let deepest = self.ideas.iter().map(|idea| idea.depth).max().unwrap_or(0);
        let root = sizes[0];
        for way in [Side::Right, Side::Left] {
            let mut widest = vec![0.0_f32; deepest + 1];
            let mut reach = vec![0.0_f32; deepest + 1];
            for index in 1..count {
                if side[index] == way {
                    let depth = self.ideas[index].depth;
                    widest[depth] = widest[depth].max(sizes[index].w);
                    reach[depth] = reach[depth].max((placed[index].anchor - placed[parent[index]].anchor).abs());
                }
            }
            let mut columns = vec![0.0_f32; deepest + 1];
            let mut x = root.w * 0.5;
            for depth in 1..=deepest {
                let least = LEVEL_GAP[(depth - 1).min(2)];
                x += least.max(reach[depth] * 0.32).min(LEVEL_GAP_MOST.max(least)).round();
                columns[depth] = x;
                x += widest[depth];
            }
            for index in 1..count {
                if side[index] == way {
                    let near = columns[self.ideas[index].depth];
                    let sign = way.sign();
                    placed[index].near = (sign * near).round();
                    placed[index].far = (sign * (near + sizes[index].w)).round();
                }
            }
        }
        placed[0].near = (-root.w * 0.5).round();
        placed[0].far = placed[0].near + root.w;

        let mut scene = Scene::default();
        self.draw_branches(&mut scene, &sizes, &placed, &side, &parent);
        self.draw_ideas(&mut scene, &sizes, &placed);
        // An unseen box on whole pixels around it all, so that fitting the scene keeps on whole
        // pixels what was placed on them here.
        if let Some(bounds) = scene.bounds(measure) {
            let (x, y) = (bounds.x.floor(), bounds.y.floor());
            let around = Rect::new(x, y, (bounds.right() - x).ceil(), (bounds.bottom() - y).ceil());
            scene.items.insert(0, Item::Rect { rect: around, radius: 0.0, fill: Paint::None, stroke: Stroke::NONE });
        }
        scene
    }
}

impl Mindmap {
    /// The family each idea belongs to: which of the root's children it is under.
    fn families(&self) -> Vec<usize> {
        let mut family = vec![0; self.ideas.len()];
        for (number, &child) in self.ideas[0].children.iter().enumerate() {
            family[child] = number;
        }
        for (index, idea) in self.ideas.iter().enumerate().skip(1) {
            for &child in &idea.children {
                family[child] = family[index];
            }
        }
        family
    }

    /// The branches: a curve from each parent to each child, and the line plain words stand on.
    fn draw_branches(&self, scene: &mut Scene, sizes: &[Sized], placed: &[Placed], side: &[Side], parent: &[usize]) {
        let families = self.families();
        for index in 1..self.ideas.len() {
            let depth = self.ideas[index].depth;
            let paint = Paint::Role(look::part(families[index]));
            let stroke = Stroke::new(paint, BRANCH_WIDTH[(depth - 1).min(2)]);
            let sign = side[index].sign();
            let from_idea = parent[index];
            let from = if from_idea == 0 {
                // From under the root's edge, so that the branches leave it as one.
                Point::new(sign * (sizes[0].w * 0.5 - 12.0).max(0.0), placed[0].anchor)
            } else {
                Point::new(placed[from_idea].far, placed[from_idea].anchor)
            };
            let line_y = placed[index].anchor + if sizes[index].look == Look::Words { 0.5 } else { 0.0 };
            let to = Point::new(placed[index].near, line_y);
            // A child a pixel or two off its parent's level would make a kink of a bend: the
            // branch leaves level with it, which an outline's side or the root hides.
            let mut from = from;
            if sizes[from_idea].look != Look::Words && (to.y - from.y).abs() < 2.5 {
                from.y = to.y;
            }
            let bend = (to.x - from.x).abs() * 0.5;
            let mut points = Scene::curve(&[
                from,
                Point::new(from.x + sign * bend, from.y),
                Point::new(to.x - sign * bend, to.y),
                to,
            ]);
            match sizes[index].look {
                // The words stand on the line, which runs on under them to their far end.
                Look::Words => points.push(Point::new(placed[index].far, line_y)),
                // Into the shape, under it, so that it meets an outline that is not square.
                _ => points.push(Point::new(to.x + sign * sizes[index].w * 0.5, to.y)),
            }
            scene.line(points, stroke);
        }
    }

    /// The ideas over their branches: the root, the shapes, and the words.
    fn draw_ideas(&self, scene: &mut Scene, sizes: &[Sized], placed: &[Placed]) {
        for (index, idea) in self.ideas.iter().enumerate() {
            let size = sizes[index];
            let left = placed[index].near.min(placed[index].far);
            let top = placed[index].anchor - size.anchor;
            let rect = Rect::new(left, top, size.w, size.h);
            match size.look {
                Look::Words => {
                    let at = Point::new(rect.center().x, placed[index].anchor - OVER_LINE);
                    let align = (Align::Middle, Align::End);
                    scene.text_at(at, align, idea.text.clone(), size.font, size.ink, Some(size.wrap));
                }
                Look::Root(shape) => {
                    let shape = if matches!(shape, Shape::Square | Shape::Rounded) { Shape::Plain } else { shape };
                    shape.draw(scene, rect, Role::Solid.into(), Stroke::NONE);
                    let at = rect.center();
                    scene.text_at(
                        at,
                        (Align::Middle, Align::Middle),
                        idea.text.clone(),
                        size.font,
                        size.ink,
                        Some(size.wrap),
                    );
                }
                Look::Shaped(shape) => {
                    shape.draw(scene, rect, Role::Node.into(), look::outline());
                    let at = rect.center();
                    scene.text_at(
                        at,
                        (Align::Middle, Align::Middle),
                        idea.text.clone(),
                        size.font,
                        size.ink,
                        Some(size.wrap),
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Roughly;

    fn parsed(text: &str) -> (Mindmap, Vec<crate::Problem>) {
        let lines: Vec<crate::Line> = text
            .lines()
            .enumerate()
            .skip(1)
            .filter(|(_, line)| !line.trim().is_empty())
            .map(|(index, line)| crate::Line {
                number: index + 1,
                indent: line.chars().take_while(|c| c.is_whitespace()).count(),
                text: line.trim(),
            })
            .collect();
        let mut source = Source { header: "", lines, problems: Vec::new() };
        let map = read(&mut source);
        (map, source.problems)
    }

    fn texts(map: &Mindmap) -> Vec<(&str, usize)> {
        map.ideas.iter().map(|idea| (idea.text.as_str(), idea.depth)).collect()
    }

    #[test]
    fn a_markdown_string_may_run_over_several_lines() {
        // Mermaid's docs: the root's words over three lines, its children set in under it.
        let (map, problems) = parsed(
            "mindmap\n    id1[\"`**Root** with\na second line\nUnicode works too: 🤓`\"]\n      id2[\"`The dog in **the** hog`\"]\n      id3[Regular labels still works]",
        );
        assert_eq!(problems, []);
        assert_eq!(
            texts(&map),
            [
                ("Root with\na second line\nUnicode works too: 🤓", 0),
                ("The dog in the hog", 1),
                ("Regular labels still works", 1)
            ]
        );
    }

    #[test]
    fn every_shape_is_read_from_its_brackets() {
        let (map, problems) = parsed(
            "mindmap\n root((The root))\n  a[Square]\n  b(Rounded)\n  c((Circle))\n  d))Bang((\n  e)Cloud(\n  f{{Hexagon}}\n  \
             Plain words (with brackets)\n  g[\"`**Bold** and (odd) words`\"]:::hot\n  ::icon(fa fa-book)\n  :::urgent large\n  h[Classed]:::a b",
        );
        assert_eq!(problems, []);
        let shapes: Vec<(&str, Shape)> = map.ideas.iter().map(|idea| (idea.text.as_str(), idea.shape)).collect();
        assert_eq!(
            shapes,
            [
                ("The root", Shape::Circle),
                ("Square", Shape::Square),
                ("Rounded", Shape::Rounded),
                ("Circle", Shape::Circle),
                ("Bang", Shape::Bang),
                ("Cloud", Shape::Cloud),
                ("Hexagon", Shape::Hexagon),
                ("Plain words (with brackets)", Shape::Plain),
                ("Bold and (odd) words", Shape::Square),
                ("Classed", Shape::Square),
            ]
        );
    }

    #[test]
    fn the_indentation_says_the_parent() {
        let (map, problems) = parsed(
            "mindmap\n  Root\n      A\n        A1\n          A1x\n     B\n        B1\n         B2\n       B3\n    C",
        );
        assert_eq!(problems, []);
        assert_eq!(
            texts(&map),
            [("Root", 0), ("A", 1), ("A1", 2), ("A1x", 3), ("B", 1), ("B1", 2), ("B2", 3), ("B3", 2), ("C", 1)]
        );
        assert_eq!(map.ideas[0].children, [1, 4, 8]);
        assert_eq!(map.ideas[4].children, [5, 7]);
    }

    #[test]
    fn what_makes_no_sense_is_said_and_the_rest_is_drawn() {
        // A second root is left out with what is under it; brackets never closed are words.
        let (map, problems) = parsed("mindmap\n Root\n  A\n  B[never closed\n Second root\n  under it\n Third");
        let lines: Vec<usize> = problems.iter().map(|problem| problem.line).collect();
        assert_eq!(lines, [5, 7], "{problems:?}");
        assert_eq!(texts(&map), [("Root", 0), ("A", 1), ("B[never closed", 1)]);
        let scene = map.layout(&Roughly, 720.0);
        assert!(scene.items.len() > 6);
    }

    #[test]
    fn hostile_text_never_panics_and_stays_finite() {
        let deep = (0..300).fold("mindmap\n".to_owned(), |text, n| text + &" ".repeat(n + 1) + "deeper\n");
        let wide = (0..5000).fold("mindmap\n root\n".to_owned(), |text, n| text + &format!("  idea {n}\n"));
        let texts = [
            "mindmap".to_owned(),
            "mindmap\n ((\n  ))\n   )(\n    [\n     {{}}\n      ::icon(\n       :::".to_owned(),
            "mindmap\n \"`\"\n  ``\n  \"\"\n  🙂漢字 é\n".to_owned(),
            deep,
            wide,
            format!("mindmap\n {}\n  {}", "long ".repeat(400), "x".repeat(3000)),
        ];
        for text in &texts {
            let (map, problems) = parsed(text);
            assert!(map.ideas.len() <= MOST && problems.len() <= 50);
            assert!(map.ideas.iter().all(|idea| idea.depth <= DEEPEST));
            let scene = map.layout(&Roughly, 720.0);
            if let Some(bounds) = scene.bounds(&Roughly) {
                assert!(bounds.w.is_finite() && bounds.h.is_finite(), "{text:.40}");
            }
        }
    }

    #[test]
    fn the_two_sides_are_about_as_tall_and_nothing_overlaps() {
        let mut text = "mindmap\n Release 2.0\n".to_owned();
        for family in 0..6 {
            text.push_str(&["  Family ", &family.to_string(), "\n"].concat());
            for leaf in 0..(family % 3 + 2) {
                let number = format!("{family}.{leaf}");
                text.push_str(&["   Leaf ", &number, "\n    Deeper ", &number, "\n"].concat());
            }
        }
        let (map, problems) = parsed(&text);
        assert_eq!(problems, []);
        let sizes = map.sizes(&Roughly);
        let mut offsets = vec![0.0; map.ideas.len()];
        let (right, left) = map.deal(&sizes, &mut offsets);
        assert_eq!(right.len() + left.len(), 6);
        assert!(!right.is_empty() && !left.is_empty());
        // The words and boxes drawn do not lie on each other.
        let scene = map.layout(&Roughly, 720.0);
        let boxes: Vec<Rect> = scene
            .items
            .iter()
            .filter(|item| matches!(item, Item::Text { .. }))
            .filter_map(|item| Scene { items: vec![item.clone()], ..Scene::default() }.bounds(&Roughly))
            .collect();
        for (a, first) in boxes.iter().enumerate() {
            for second in &boxes[a + 1..] {
                assert!(!first.grown(-0.5).overlaps(second.grown(-0.5)), "{first:?} {second:?}");
            }
        }
        // Each side's words stand on their side of the root.
        let root = scene.items.iter().find_map(|item| match item {
            Item::Text { text, at, .. } if text == "Release 2.0" => Some(at.x),
            _ => None,
        });
        let root = root.unwrap();
        for item in &scene.items {
            if let Item::Text { text, at, .. } = item
                && text.starts_with("Leaf")
            {
                assert!((at.x - root).abs() > 60.0, "{text} at {at:?}");
            }
        }
    }

    #[test]
    fn the_samples_read_without_a_problem() {
        for (name, text) in samples() {
            let diagram = crate::parse(&text).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(diagram.problems, [], "{name}");
            let scene = diagram.layout(&Roughly, 760.0);
            assert!(scene.width > 100.0, "{name}: {}", scene.width);
        }
    }

    /// The mind maps among the samples, with their text.
    fn samples() -> Vec<(String, String)> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
        let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
        let mut found: Vec<(String, String)> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("mindmap-")))
            .filter_map(|path| Some((path.display().to_string(), std::fs::read_to_string(&path).ok()?)))
            .collect();
        found.sort();
        found
    }
}
