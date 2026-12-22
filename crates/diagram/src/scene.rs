//! What a diagram is drawn from: rectangles, polygons, lines, sectors and words, in logical pixels
//! from the scene's top left. A scene names no colour of a theme: it paints with [`Role`]s, which
//! whoever draws it turns into its own colours, so one layout serves every theme. Everything a
//! diagram type draws is made of these few items, which is all a renderer has to know.

/// A place in a scene.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Point {
    /// From the left.
    pub x: f32,
    /// From the top.
    pub y: f32,
}

impl Point {
    /// The point at `x`, `y`.
    #[must_use]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    /// How far it is from `other`.
    #[must_use]
    pub fn distance(self, other: Self) -> f32 {
        (self.x - other.x).hypot(self.y - other.y)
    }

    /// The point `t` of the way to `other` (`0..=1`).
    #[must_use]
    pub fn toward(self, other: Self, t: f32) -> Self {
        Self::new(self.x + (other.x - self.x) * t, self.y + (other.y - self.y) * t)
    }
}

/// A box in a scene.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub w: f32,
    /// Height.
    pub h: f32,
}

impl Rect {
    /// The box at `x`, `y`, `w` wide and `h` tall.
    #[must_use]
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// The box of this size around `center`.
    #[must_use]
    pub fn around(center: Point, (w, h): (f32, f32)) -> Self {
        Self::new(center.x - w * 0.5, center.y - h * 0.5, w, h)
    }

    /// Its right edge.
    #[must_use]
    pub fn right(self) -> f32 {
        self.x + self.w
    }

    /// Its bottom edge.
    #[must_use]
    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    /// Its middle.
    #[must_use]
    pub fn center(self) -> Point {
        Point::new(self.x + self.w * 0.5, self.y + self.h * 0.5)
    }

    /// The same box moved by `dx`, `dy`.
    #[must_use]
    pub fn moved(self, dx: f32, dy: f32) -> Self {
        Self::new(self.x + dx, self.y + dy, self.w, self.h)
    }

    /// The same box grown by `by` on every side (shrunk by a negative one).
    #[must_use]
    pub fn grown(self, by: f32) -> Self {
        Self::new(self.x - by, self.y - by, (self.w + 2.0 * by).max(0.0), (self.h + 2.0 * by).max(0.0))
    }

    /// The smallest box that holds this one and `other`.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Self::new(x, y, self.right().max(other.right()) - x, self.bottom().max(other.bottom()) - y)
    }

    /// Whether `other` lies in it, `slack` forgiven.
    #[must_use]
    pub fn holds(self, other: Self, slack: f32) -> bool {
        other.x >= self.x - slack
            && other.y >= self.y - slack
            && other.right() <= self.right() + slack
            && other.bottom() <= self.bottom() + slack
    }

    /// Whether it and `other` share more than an edge.
    #[must_use]
    pub fn overlaps(self, other: Self) -> bool {
        self.x < other.right() && other.x < self.right() && self.y < other.bottom() && other.y < self.bottom()
    }
}

/// What a colour is for. Whoever draws the scene gives each a colour of its theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// Words that matter: a node's label, a title.
    Ink,
    /// Words beside them: a label on a line, an axis.
    Muted,
    /// The quietest words: a caption, a tick's number.
    Faint,
    /// The outline of a node.
    Stroke,
    /// A line between nodes, and its arrowhead.
    Edge,
    /// The lines that only guide the eye: a grid, a lifeline, the frame of a group.
    Grid,
    /// What a node is filled with.
    Node,
    /// What a group of nodes is filled with: barely there.
    Group,
    /// What the diagram stands on: behind a label that lies on a line.
    Canvas,
    /// A fill that stands out: a start dot, an active bar.
    Solid,
    /// Words on [`Role::Solid`].
    OnSolid,
    /// Critical, failed, removed.
    Bad,
    /// The nth of several things side by side (a series, a slice, a lane, a branch, an actor),
    /// counted from 0 in the order they are told: each has a colour of its own, the theme's, in
    /// an order that sets neighbours apart. Past the theme's colours they are greys.
    Part(u8),
    /// The colour of [`Role::Part`], faint: the same thing where there is less of it yet (a task
    /// that is planned, beside one that is being worked on).
    Soft(u8),
    /// The colour of [`Role::Part`], only a breath of it: the ground of the nth group, which
    /// what stands on it is read against.
    Tint(u8),
}

/// What something is painted with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Paint {
    /// Nothing.
    #[default]
    None,
    /// A colour of the theme.
    Role(Role),
    /// A colour the diagram's text asked for by name.
    Rgb(u8, u8, u8),
    /// A colour the diagram's text asked for, laid faintly over what the diagram stands on: a
    /// ground for other things to stand on.
    Wash(u8, u8, u8),
}

impl Paint {
    /// Whether it paints nothing.
    #[must_use]
    pub fn is_none(self) -> bool {
        self == Self::None
    }
}

impl From<Role> for Paint {
    fn from(role: Role) -> Self {
        Self::Role(role)
    }
}

/// How a line is broken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Dash {
    /// Not at all.
    #[default]
    Solid,
    /// Into dashes.
    Dashed,
    /// Into dots.
    Dotted,
}

/// How a line or an outline is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Stroke {
    /// Its colour; [`Paint::None`] draws none.
    pub paint: Paint,
    /// Its width.
    pub width: f32,
    /// How it is broken.
    pub dash: Dash,
}

impl Stroke {
    /// No line at all.
    pub const NONE: Self = Self { paint: Paint::None, width: 0.0, dash: Dash::Solid };

    /// A solid line of `paint`, `width` wide.
    #[must_use]
    pub fn new(paint: impl Into<Paint>, width: f32) -> Self {
        Self { paint: paint.into(), width, dash: Dash::Solid }
    }

    /// The same line, broken as `dash` says.
    #[must_use]
    pub fn dashed(self, dash: Dash) -> Self {
        Self { dash, ..self }
    }
}

/// How words are set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Font {
    /// Size in logical pixels.
    pub size: f32,
    /// Heavier.
    pub bold: bool,
    /// In the fixed-width face.
    pub mono: bool,
}

impl Font {
    /// A node's label.
    pub const LABEL: Self = Self { size: 13.0, bold: false, mono: false };
    /// A label that leads: a participant, a class's name.
    pub const STRONG: Self = Self { size: 13.0, bold: true, mono: false };
    /// What stands on a line or beside an axis.
    pub const SMALL: Self = Self { size: 11.5, bold: false, mono: false };
    /// A caption over a group.
    pub const CAPTION: Self = Self { size: 11.5, bold: true, mono: false };
    /// The diagram's title.
    pub const TITLE: Self = Self { size: 15.0, bold: true, mono: false };
    /// Code: a member of a class, a column of a table.
    pub const MONO: Self = Self { size: 12.0, bold: false, mono: true };
}

/// Where words stand against the point they are placed at, along one axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    /// They start at it (left, or top).
    Start,
    /// They are centred on it.
    #[default]
    Middle,
    /// They end at it (right, or bottom).
    End,
}

/// Measures words, for whoever lays a diagram out: the renderer that will draw them knows.
pub trait Measure {
    /// The width and height of `text` set in `font`, broken into lines at its line breaks and,
    /// with a `wrap`, wherever a line would grow wider than that.
    fn text(&self, text: &str, font: Font, wrap: Option<f32>) -> (f32, f32);
}

/// A measure that needs no font: every character as wide as an average one. For tests, and for
/// laying out where nothing draws.
#[derive(Debug, Clone, Copy, Default)]
pub struct Roughly;

impl Measure for Roughly {
    fn text(&self, text: &str, font: Font, wrap: Option<f32>) -> (f32, f32) {
        let wide = font.size * if font.mono { 0.6 } else { 0.54 };
        let (mut width, mut lines) = (0.0_f32, 0_usize);
        for line in text.split('\n') {
            let line_width = line.chars().count() as f32 * wide;
            let rows = wrap.filter(|wrap| *wrap > 0.0).map_or(1.0, |wrap| (line_width / wrap).ceil().max(1.0));
            width = width.max(if rows > 1.0 { wrap.unwrap_or(line_width) } else { line_width });
            lines += rows as usize;
        }
        (width, lines.max(1) as f32 * font.size * 1.45)
    }
}

/// One thing to draw. Later items lie over earlier ones.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    /// A box, its corners rounded by `radius` (half its height makes a pill, and of a square a circle).
    Rect {
        /// Where it is.
        rect: Rect,
        /// How round its corners are.
        radius: f32,
        /// What it is filled with.
        fill: Paint,
        /// Its outline.
        stroke: Stroke,
    },
    /// A closed convex shape through `points`.
    Polygon {
        /// Its corners, in order around it.
        points: Vec<Point>,
        /// What it is filled with.
        fill: Paint,
        /// Its outline.
        stroke: Stroke,
    },
    /// An open line through `points`, its joints and ends round. A curve comes as the many short
    /// stretches it was cut into.
    Line {
        /// The points it runs through.
        points: Vec<Point>,
        /// How it is drawn.
        stroke: Stroke,
    },
    /// A slice of a disc or of a ring.
    Sector {
        /// The middle of the disc.
        center: Point,
        /// To its outer edge.
        radius: f32,
        /// To its inner edge: 0 for a slice of a whole disc.
        inner: f32,
        /// Where it starts, in turns clockwise from the top.
        start: f32,
        /// How far it reaches, in turns.
        sweep: f32,
        /// What it is filled with.
        fill: Paint,
    },
    /// Words.
    Text {
        /// The point they are placed at.
        at: Point,
        /// Where they stand against it: across, then down.
        align: (Align, Align),
        /// The words; a line break breaks the line.
        text: String,
        /// How they are set.
        font: Font,
        /// Their colour.
        paint: Paint,
        /// The width they are wrapped at, if any. Their lines are centred when they are.
        wrap: Option<f32>,
    },
}

/// What stands at the end of a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Head {
    /// Nothing.
    #[default]
    None,
    /// A filled arrowhead.
    Arrow,
    /// An open arrowhead: two strokes.
    Open,
    /// A hollow triangle: inheritance.
    Triangle,
    /// A filled dot.
    Dot,
    /// A hollow circle.
    Ring,
    /// A cross: a message that was lost, an end.
    Cross,
    /// A diamond, filled (composition) or hollow (aggregation).
    Diamond(bool),
    /// Exactly one: two bars across the line.
    One,
    /// None or one: a circle and a bar.
    ZeroOrOne,
    /// One or more: a bar and a crow's foot.
    OneOrMany,
    /// None or more: a circle and a crow's foot.
    ZeroOrMany,
}

/// A laid-out diagram: its size, and what to draw in it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Scene {
    /// How wide it is.
    pub width: f32,
    /// How tall it is.
    pub height: f32,
    /// What to draw, the undermost first.
    pub items: Vec<Item>,
}

/// How many stretches a curve is cut into for each pixel it is long, and at least and at most.
const CURVE_STEPS: (f32, usize, usize) = (0.2, 6, 32);

impl Scene {
    /// A box.
    pub fn rect(&mut self, rect: Rect, radius: f32, fill: impl Into<Paint>, stroke: Stroke) {
        self.items.push(Item::Rect { rect, radius, fill: fill.into(), stroke });
    }

    /// A closed convex shape. Fewer than three points draw nothing.
    pub fn polygon(&mut self, points: Vec<Point>, fill: impl Into<Paint>, stroke: Stroke) {
        if points.len() >= 3 {
            self.items.push(Item::Polygon { points, fill: fill.into(), stroke });
        }
    }

    /// An open line through `points`. Fewer than two draw nothing.
    pub fn line(&mut self, points: Vec<Point>, stroke: Stroke) {
        if points.len() >= 2 && !stroke.paint.is_none() {
            self.items.push(Item::Line { points, stroke });
        }
    }

    /// A slice of a disc (`inner` 0) or of a ring, in turns clockwise from the top.
    pub fn sector(
        &mut self,
        center: Point,
        (radius, inner): (f32, f32),
        (start, sweep): (f32, f32),
        fill: impl Into<Paint>,
    ) {
        if sweep > 0.0 && radius > 0.0 {
            self.items.push(Item::Sector { center, radius, inner, start, sweep, fill: fill.into() });
        }
    }

    /// Words centred on `at`.
    pub fn text(&mut self, at: Point, text: impl Into<String>, font: Font, paint: impl Into<Paint>) {
        self.text_at(at, (Align::Middle, Align::Middle), text, font, paint, None);
    }

    /// Words placed against `at` as `align` says (across, then down), wrapped at `wrap`.
    pub fn text_at(
        &mut self,
        at: Point,
        align: (Align, Align),
        text: impl Into<String>,
        font: Font,
        paint: impl Into<Paint>,
        wrap: Option<f32>,
    ) {
        let text = text.into();
        if !text.trim().is_empty() {
            self.items.push(Item::Text { at, align, text, font, paint: paint.into(), wrap });
        }
    }

    /// What stands at the end of a line that arrives at `tip` from `from`, drawn in the line's
    /// colour. Returns how much shorter the line itself should end, so that it does not show
    /// through a hollow head or blunt a pointed one.
    pub fn head(&mut self, head: Head, tip: Point, from: Point, stroke: Stroke) -> f32 {
        let length = tip.distance(from);
        if head == Head::None || length < 0.01 {
            return 0.0;
        }
        // Along the line towards the tip, and across it.
        let (ax, ay) = ((tip.x - from.x) / length, (tip.y - from.y) / length);
        let at = |back: f32, side: f32| Point::new(tip.x - ax * back - ay * side, tip.y - ay * back + ax * side);
        let solid = Stroke { dash: Dash::Solid, ..stroke };
        let thin = Stroke { width: stroke.width.max(1.0), ..solid };
        let canvas = Paint::Role(Role::Canvas);
        match head {
            Head::None => 0.0,
            Head::Arrow => {
                self.polygon(vec![tip, at(9.0, 4.2), at(9.0, -4.2)], stroke.paint, Stroke::NONE);
                7.0
            }
            Head::Open => {
                self.line(vec![at(8.0, 4.5), tip, at(8.0, -4.5)], thin);
                0.0
            }
            Head::Triangle => {
                self.polygon(vec![tip, at(11.0, 6.0), at(11.0, -6.0)], canvas, thin);
                11.0
            }
            Head::Dot => {
                self.rect(Rect::around(at(4.0, 0.0), (8.0, 8.0)), 4.0, stroke.paint, Stroke::NONE);
                7.0
            }
            Head::Ring => {
                self.rect(Rect::around(at(4.5, 0.0), (9.0, 9.0)), 4.5, canvas, thin);
                9.0
            }
            Head::Cross => {
                self.line(vec![at(1.0, 4.5), at(10.0, -4.5)], thin);
                self.line(vec![at(1.0, -4.5), at(10.0, 4.5)], thin);
                0.0
            }
            Head::Diamond(filled) => {
                let fill = if filled { stroke.paint } else { canvas };
                self.polygon(vec![tip, at(7.0, 4.5), at(14.0, 0.0), at(7.0, -4.5)], fill, thin);
                14.0
            }
            Head::One | Head::ZeroOrOne | Head::OneOrMany | Head::ZeroOrMany => {
                let many = matches!(head, Head::OneOrMany | Head::ZeroOrMany);
                if many {
                    // The crow's foot: three toes that meet a little way back.
                    self.line(vec![at(0.0, 6.0), at(10.0, 0.0), at(0.0, -6.0)], thin);
                } else {
                    self.line(vec![at(5.0, 6.0), at(5.0, -6.0)], thin);
                }
                if matches!(head, Head::ZeroOrOne | Head::ZeroOrMany) {
                    self.rect(Rect::around(at(15.5, 0.0), (9.0, 9.0)), 4.5, canvas, thin);
                } else {
                    self.line(vec![at(11.0, 6.0), at(11.0, -6.0)], thin);
                }
                0.0
            }
        }
    }

    /// A line through `points` with `start` at its first point and `end` at its last, each in
    /// the line's colour. The line is shortened where a head asks for it.
    pub fn arrow(&mut self, mut points: Vec<Point>, stroke: Stroke, (start, end): (Head, Head)) {
        if points.len() < 2 {
            return;
        }
        let mut heads = Scene::default();
        // A head points along the line's last stretch that is long enough to tell a direction.
        let tip = points[points.len() - 1];
        if let Some(from) = points.iter().rev().find(|point| point.distance(tip) > 3.0).copied() {
            shorten(&mut points, heads.head(end, tip, from, stroke), true);
        }
        let tip = points[0];
        if let Some(from) = points.iter().find(|point| point.distance(tip) > 3.0).copied() {
            shorten(&mut points, heads.head(start, tip, from, stroke), false);
        }
        self.line(points, stroke);
        self.items.append(&mut heads.items);
    }

    /// A smooth line through a chain of cubic curves: `points` holds the first point, then for
    /// each curve its two control points and its end. Returns the points it was cut into.
    #[must_use]
    pub fn curve(points: &[Point]) -> Vec<Point> {
        let Some(&first) = points.first() else { return Vec::new() };
        let mut out = vec![first];
        let mut from = first;
        for &[c1, c2, to] in points[1..].as_chunks::<3>().0 {
            let length = from.distance(c1) + c1.distance(c2) + c2.distance(to);
            let straight = (length - from.distance(to)).abs() < 0.05;
            let steps =
                if straight { 1 } else { ((length * CURVE_STEPS.0) as usize).clamp(CURVE_STEPS.1, CURVE_STEPS.2) };
            for step in 1..=steps {
                let along = step as f32 / steps as f32;
                let left = 1.0 - along;
                // How much each of the curve's four points weighs here.
                let weigh =
                    [left * left * left, 3.0 * left * left * along, 3.0 * left * along * along, along * along * along];
                let mix = |of: fn(Point) -> f32| {
                    weigh[0] * of(from) + weigh[1] * of(c1) + weigh[2] * of(c2) + weigh[3] * of(to)
                };
                out.push(Point::new(mix(|point| point.x), mix(|point| point.y)));
            }
            from = to;
        }
        out
    }

    /// Everything of `other`, moved by `dx`, `dy`, over what is here.
    pub fn append(&mut self, mut other: Scene, dx: f32, dy: f32) {
        other.shift(dx, dy);
        self.items.append(&mut other.items);
    }

    /// Moves everything by `dx`, `dy`.
    pub fn shift(&mut self, dx: f32, dy: f32) {
        let moved = |point: &mut Point| *point = Point::new(point.x + dx, point.y + dy);
        for item in &mut self.items {
            match item {
                Item::Rect { rect, .. } => *rect = rect.moved(dx, dy),
                Item::Polygon { points, .. } | Item::Line { points, .. } => points.iter_mut().for_each(moved),
                Item::Sector { center, .. } => moved(center),
                Item::Text { at, .. } => moved(at),
            }
        }
    }

    /// Puts an unseen box on whole pixels around it all, so that fitting the scene keeps on whole pixels what
    /// was placed on them.
    pub fn frame(&mut self, measure: &dyn Measure) {
        if let Some(bounds) = self.bounds(measure) {
            let (x, y) = (bounds.x.floor(), bounds.y.floor());
            let around = Rect::new(x, y, (bounds.right() - x).ceil(), (bounds.bottom() - y).ceil());
            self.items.insert(0, Item::Rect { rect: around, radius: 0.0, fill: Paint::None, stroke: Stroke::NONE });
        }
    }

    /// The box around everything in it, words measured by `measure`. `None` when it is empty.
    #[must_use]
    pub fn bounds(&self, measure: &dyn Measure) -> Option<Rect> {
        let around = |points: &[Point], pad: f32| {
            let (mut low, mut high) = (Point::new(f32::MAX, f32::MAX), Point::new(f32::MIN, f32::MIN));
            for point in points {
                low = Point::new(low.x.min(point.x), low.y.min(point.y));
                high = Point::new(high.x.max(point.x), high.y.max(point.y));
            }
            Rect::new(low.x, low.y, high.x - low.x, high.y - low.y).grown(pad)
        };
        let of = |item: &Item| match item {
            Item::Rect { rect, stroke, .. } => rect.grown(stroke.width * 0.5),
            Item::Polygon { points, stroke, .. } | Item::Line { points, stroke } => around(points, stroke.width * 0.5),
            Item::Sector { center, radius, .. } => Rect::around(*center, (2.0 * radius, 2.0 * radius)),
            Item::Text { at, align, text, font, wrap, .. } => {
                let (w, h) = measure.text(text, *font, *wrap);
                let along = |align: Align, size: f32| match align {
                    Align::Start => 0.0,
                    Align::Middle => size * 0.5,
                    Align::End => size,
                };
                Rect::new(at.x - along(align.0, w), at.y - along(align.1, h), w, h)
            }
        };
        self.items.iter().map(of).reduce(Rect::union)
    }

    /// Moves everything so that `margin` is left around it, and sets the scene's size to that.
    /// An empty scene keeps no size.
    pub fn fit(&mut self, measure: &dyn Measure, margin: f32) {
        let Some(bounds) = self.bounds(measure) else {
            (self.width, self.height) = (0.0, 0.0);
            return;
        };
        // By whole pixels: what was laid out on them stays on them, and stays sharp.
        let (dx, dy) = ((margin - bounds.x).ceil(), (margin - bounds.y).ceil());
        self.shift(dx, dy);
        (self.width, self.height) = ((bounds.right() + dx + margin).ceil(), (bounds.bottom() + dy + margin).ceil());
    }
}

/// Takes `cut` off the end of the line through `points` (`end`) or off its start, along the
/// line: a curve ends in many short stretches, and a head may cover several of them. A line
/// shorter than its head is left as it is.
fn shorten(points: &mut Vec<Point>, mut cut: f32, end: bool) {
    if cut <= 0.0 {
        return;
    }
    if !end {
        points.reverse();
    }
    while let [.., before, tip] = points[..] {
        let length = tip.distance(before);
        if length > cut {
            let last = points.len() - 1;
            points[last] = tip.toward(before, cut / length);
            break;
        }
        if points.len() == 2 {
            break;
        }
        cut -= length;
        points.pop();
    }
    if !end {
        points.reverse();
    }
}

#[cfg(test)]
impl Scene {
    /// Its words, in the order they are drawn.
    pub(crate) fn texts(&self) -> Vec<&str> {
        self.word_boxes().into_iter().map(|(text, _)| text).collect()
    }

    /// Its words and the box each piece of them takes.
    pub(crate) fn word_boxes(&self) -> Vec<(&str, Rect)> {
        let mut found = Vec::new();
        for item in &self.items {
            if let Item::Text { text, .. } = item {
                let one = Self { items: vec![item.clone()], ..Self::default() };
                found.push((text.as_str(), one.bounds(&Roughly).expect("words take room")));
            }
        }
        found
    }

    /// Fails when two pieces of its words lie on each other by more than `slack` on every side.
    pub(crate) fn assert_words_apart(&self, slack: f32) {
        let found = self.word_boxes();
        for (index, (text, rect)) in found.iter().enumerate() {
            for (other, there) in &found[index + 1..] {
                assert!(!rect.grown(-slack).overlaps(there.grown(-slack)), "{text} overlaps {other}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scene_is_fitted_around_what_it_holds() {
        let mut scene = Scene::default();
        scene.rect(Rect::new(40.0, 30.0, 100.0, 50.0), 8.0, Role::Node, Stroke::new(Role::Stroke, 1.0));
        scene.line(vec![Point::new(-20.0, 55.0), Point::new(40.0, 55.0)], Stroke::new(Role::Edge, 2.0));
        scene.text(Point::new(90.0, 100.0), "below", Font::LABEL, Role::Ink);
        scene.fit(&Roughly, 12.0);
        // At least the margin around it, and less than a pixel more: it is moved by whole pixels,
        // so that the box that stood on whole pixels still does.
        let bounds = scene.bounds(&Roughly).unwrap();
        assert!((12.0..13.0).contains(&bounds.x) && (12.0..13.0).contains(&bounds.y), "{bounds:?}");
        assert!((12.0..13.0).contains(&(scene.width - bounds.right())), "{} {bounds:?}", scene.width);
        assert!((12.0..13.0).contains(&(scene.height - bounds.bottom())) && scene.height > 90.0);
        assert!(matches!(scene.items[0], Item::Rect { rect, .. } if rect.x.fract() == 0.0 && rect.y.fract() == 0.0));
        // Nothing to draw: no size, and nothing that is not a number.
        let mut empty = Scene::default();
        empty.text(Point::default(), "  ", Font::LABEL, Role::Ink);
        empty.line(vec![Point::default()], Stroke::new(Role::Edge, 1.0));
        empty.polygon(vec![Point::default(); 2], Role::Node, Stroke::NONE);
        empty.fit(&Roughly, 12.0);
        assert_eq!((empty.items.len(), empty.width, empty.height), (0, 0.0, 0.0));
    }

    #[test]
    fn a_curve_is_cut_into_stretches_that_follow_it() {
        let (a, b) = (Point::new(0.0, 0.0), Point::new(100.0, 80.0));
        let bent = Scene::curve(&[a, Point::new(0.0, 40.0), Point::new(100.0, 40.0), b]);
        assert!(bent.len() > 6 && bent[0] == a && bent[bent.len() - 1] == b);
        assert!(bent.windows(2).all(|pair| pair[1].y >= pair[0].y - 0.01), "it never turns back");
        // A straight one needs no cutting, and a chain missing a point ends at its last whole curve.
        let straight = Scene::curve(&[a, a.toward(b, 0.3), a.toward(b, 0.7), b, Point::new(5.0, 5.0)]);
        assert_eq!(straight, [a, b]);
        assert!(Scene::curve(&[]).is_empty());
    }

    #[test]
    fn a_head_stands_at_the_end_of_its_line_and_shortens_it() {
        let stroke = Stroke::new(Role::Edge, 1.5).dashed(Dash::Dashed);
        let mut scene = Scene::default();
        let points = vec![Point::new(0.0, 0.0), Point::new(0.0, 99.0), Point::new(0.0, 100.0)];
        scene.arrow(points, stroke, (Head::None, Head::Arrow));
        let [Item::Line { points, .. }, Item::Polygon { points: head, fill, .. }] = &scene.items[..] else {
            panic!("a line under its head: {:?}", scene.items)
        };
        assert_eq!(
            points[..],
            [Point::new(0.0, 0.0), Point::new(0.0, 93.0)],
            "the line ends inside the head, however short its last stretch"
        );
        assert_eq!((head[0], *fill), (Point::new(0.0, 100.0), Paint::Role(Role::Edge)));
        assert!(
            head[1..].iter().all(|point| (point.y - 91.0).abs() < 0.01),
            "it points down, as the line runs: {head:?}"
        );
        // Every head draws without a number that is none, also on a line of no length.
        for head in [
            Head::Open,
            Head::Triangle,
            Head::Dot,
            Head::Ring,
            Head::Cross,
            Head::Diamond(true),
            Head::One,
            Head::ZeroOrOne,
            Head::OneOrMany,
            Head::ZeroOrMany,
        ] {
            let mut scene = Scene::default();
            scene.arrow(vec![Point::new(5.0, 5.0), Point::new(60.0, 5.0)], stroke, (head, head));
            scene.arrow(vec![Point::new(5.0, 5.0), Point::new(5.0, 5.0)], stroke, (head, head));
            assert!(scene.items.len() >= 3, "{head:?}");
            let bounds = scene.bounds(&Roughly).unwrap();
            assert!(bounds.w.is_finite() && bounds.h.is_finite() && bounds.w < 80.0, "{head:?}");
        }
    }
}
