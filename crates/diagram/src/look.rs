//! What the kinds of diagram share so that they look alike: the strokes, the paddings, a node's
//! box, a group's frame and the words on a line. A kind draws through these wherever it can, so
//! that changing the look here changes it everywhere.

use crate::scene::{Align, Font, Measure, Paint, Point, Rect, Role, Scene, Stroke};

/// How round a node's corners are.
pub const RADIUS: f32 = 7.0;
/// Room between a node's words and its outline: across, and up and down.
pub const PAD: (f32, f32) = (16.0, 10.0);
/// The width a node's words are wrapped at.
pub const WRAP: f32 = 220.0;
/// No node is smaller than this.
pub const SMALLEST: (f32, f32) = (48.0, 38.0);
/// Room around the words that lie on a line: across, and up and down.
pub const PLATE: (f32, f32) = (6.0, 3.0);

/// The outline of a node.
#[must_use]
pub fn outline() -> Stroke {
    Stroke::new(Role::Stroke, 1.0)
}

/// A line between nodes.
#[must_use]
pub fn edge() -> Stroke {
    Stroke::new(Role::Edge, 1.5)
}

/// A line that only guides the eye.
#[must_use]
pub fn guide() -> Stroke {
    Stroke::new(Role::Grid, 1.0)
}

/// How large the box of a node with these words is.
#[must_use]
pub fn boxed(measure: &dyn Measure, text: &str, font: Font) -> (f32, f32) {
    let (w, h) = measure.text(text, font, Some(WRAP));
    ((w + 2.0 * PAD.0).max(SMALLEST.0).ceil(), (h + 2.0 * PAD.1).max(SMALLEST.1).ceil())
}

/// A node as a plain box with its words in its middle.
pub fn node(scene: &mut Scene, rect: Rect, text: &str, font: Font) {
    scene.rect(rect, RADIUS, Role::Node, outline());
    words(scene, rect, text, font, Role::Ink);
}

/// Words in the middle of `rect`, wrapped as [`boxed`] measured them.
pub fn words(scene: &mut Scene, rect: Rect, text: &str, font: Font, paint: impl Into<Paint>) {
    scene.text_at(rect.center(), (Align::Middle, Align::Middle), text, font, paint, Some(WRAP));
}

/// How much room the words on a line take, plate included: zeros for no words.
#[must_use]
pub fn plate(measure: &dyn Measure, text: &str) -> (f32, f32) {
    if text.trim().is_empty() {
        return (0.0, 0.0);
    }
    let (w, h) = measure.text(text, Font::SMALL, Some(WRAP));
    ((w + 2.0 * PLATE.0).ceil(), (h + 2.0 * PLATE.1).ceil())
}

/// The words on a line, centred on `at`, on a plate so that the line does not run through them. The plate
/// is of `ground`, what is under them, so that it does not show as a patch. `room` is what [`plate`] said
/// they take.
pub fn on_line(scene: &mut Scene, at: Point, room: (f32, f32), text: &str, ground: impl Into<Paint>) {
    if room.0 <= 0.0 {
        return;
    }
    scene.rect(Rect::around(at, room), 4.0, ground, Stroke::NONE);
    scene.text_at(at, (Align::Middle, Align::Middle), text, Font::SMALL, Role::Muted, Some(WRAP));
}

/// What lies under `words` when `groups` (each frame with what it is filled with, a group
/// after the ones it is in) are drawn on the canvas: the fill of the innermost that holds them.
#[must_use]
pub fn ground(words: Rect, groups: impl IntoIterator<Item = (Rect, Paint)>) -> Paint {
    let mut under = (f32::INFINITY, Paint::Role(Role::Canvas));
    for (frame, fill) in groups {
        if frame.holds(words, 0.0) && frame.w * frame.h <= under.0 {
            under = (frame.w * frame.h, fill);
        }
    }
    under.1
}

/// The least room between a group's caption and the side of its frame: clear of the frame's
/// rounded corner.
const CAPTION_INSET: f32 = 10.0;
/// How far the bracket under a section's name bends down at its ends.
const BRACKET: f32 = 5.0;

/// Names what stands under each stretch of `runs` (its left, its right, its name): the name
/// centred over a bracket that spans the stretch, all from `top` down. Returns where the
/// brackets end.
pub fn sections(scene: &mut Scene, measure: &dyn Measure, runs: &[(f32, f32, &str)], top: f32) -> f32 {
    let tallest = runs
        .iter()
        .map(|(left, right, name)| measure.text(name, Font::CAPTION, Some(right - left)).1)
        .fold(0.0_f32, f32::max);
    let level = (top + tallest + 4.0).round() + 0.5;
    for &(left, right, name) in runs {
        let at = Point::new(f32::midpoint(left, right).round(), level - 4.0);
        scene.text_at(at, (Align::Middle, Align::End), name, Font::CAPTION, Role::Faint, Some(right - left));
        let bracket = vec![
            Point::new(left + 0.5, level + BRACKET),
            Point::new(left + 0.5, level),
            Point::new(right - 0.5, level),
            Point::new(right - 0.5, level + BRACKET),
        ];
        scene.line(bracket, guide());
    }
    level + BRACKET
}

/// How much room a group's caption takes: zeros for none.
#[must_use]
pub fn caption(measure: &dyn Measure, text: &str) -> (f32, f32) {
    if text.trim().is_empty() { (0.0, 0.0) } else { measure.text(text, Font::CAPTION, None) }
}

/// The nth of several things side by side, counted from 0: past what a byte counts they are all
/// the last, which is a grey like every part past the theme's colours.
#[must_use]
pub fn part(nth: usize) -> Role {
    Role::Part(u8::try_from(nth).unwrap_or(u8::MAX))
}

/// What the nth group of a diagram stands on: a breath of the nth colour, so that the groups
/// are told apart at a glance. Past the theme's colours it is a grey.
#[must_use]
pub fn group_ground(nth: usize) -> Paint {
    Paint::Role(Role::Tint(u8::try_from(nth).unwrap_or(u8::MAX)))
}

/// The frame of the nth group of nodes.
pub fn group(scene: &mut Scene, rect: Rect, nth: usize) {
    scene.rect(rect, 10.0, group_ground(nth), guide());
}

/// A group's caption, in the top corner of its frame that none of `lines` runs through: the
/// left one if it can be. Where both are crossed it stands on a plate of the group's `ground`,
/// so that it is read all the same. Drawn after the lines.
pub fn group_caption(
    scene: &mut Scene,
    measure: &dyn Measure,
    rect: Rect,
    (text, ground): (&str, Paint),
    lines: &[&[Point]],
) {
    let (w, h) = caption(measure, text);
    if w <= 0.0 {
        return;
    }
    // In line with what the group holds; or, where a line runs there, nearer the frame's side.
    let pad = crate::graph::GROUP_PAD;
    let at = |side: f32, left: bool| {
        Rect::new(if left { rect.x + side } else { rect.right() - side - w }, rect.y + pad, w, h)
    };
    let corners = [at(pad, true), at(pad, false), at(CAPTION_INSET, true), at(CAPTION_INSET, false)];
    let free = |corner: &Rect| {
        lines.iter().all(|line| line.windows(2).all(|pair| !crosses(pair[0], pair[1], corner.grown(5.0))))
    };
    let place = corners.iter().find(|corner| free(corner)).copied();
    let place = place.unwrap_or_else(|| {
        scene.rect(corners[0].grown(4.0), 3.0, ground, Stroke::NONE);
        corners[0]
    });
    scene.text_at(Point::new(place.x, place.y), (Align::Start, Align::Start), text, Font::CAPTION, Role::Faint, None);
}

/// The corners of a diamond in `rect`.
#[must_use]
pub fn diamond(rect: Rect) -> Vec<Point> {
    let center = rect.center();
    vec![
        Point::new(center.x, rect.y),
        Point::new(rect.right(), center.y),
        Point::new(center.x, rect.bottom()),
        Point::new(rect.x, center.y),
    ]
}

/// Whether the stretch from `a` to `b` runs through `rect`.
#[must_use]
pub fn crosses(a: Point, b: Point, rect: Rect) -> bool {
    // The part of the stretch that lies between the box's left and right, and its top and bottom.
    let (mut enters, mut leaves) = (0.0_f32, 1.0_f32);
    for (from, way, low, high) in [(a.x, b.x - a.x, rect.x, rect.right()), (a.y, b.y - a.y, rect.y, rect.bottom())] {
        if way.abs() < 1e-6 {
            if from < low || from > high {
                return false;
            }
        } else {
            let (one, other) = ((low - from) / way, (high - from) / way);
            (enters, leaves) = (enters.max(one.min(other)), leaves.min(one.max(other)));
        }
    }
    enters <= leaves
}

/// What words are painted with on `fill`. On a colour of the diagram's own: the colour `asked`
/// for them, else whichever of dark and light is read best. On the theme's: the theme's ink,
/// whatever was asked, since a colour chosen without the ground under it may be that ground's own.
#[must_use]
pub fn ink_on(fill: Paint, asked: Option<Paint>) -> Paint {
    match fill {
        Paint::Rgb(r, g, b) => asked.unwrap_or_else(|| {
            let bright = (0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b)) / 255.0;
            if bright > 0.58 { Paint::Rgb(24, 24, 27) } else { Paint::Rgb(250, 250, 250) }
        }),
        _ => Paint::Role(Role::Ink),
    }
}

/// Leads an end of a line on to a shape. A line is laid out to stop at the box around a node
/// (`rect`); where the node's `outline` lies inside that box (a slanted side, a round end), the
/// line goes on the way it was going until it meets it. `end` says which end of `points`.
pub fn meet(points: &mut Vec<Point>, rect: Rect, outline: &[Point], end: bool) {
    let Some(&from) = (if end { points.last() } else { points.first() }) else { return };
    // Into the box from the side the line stops at.
    let sides = [
        ((from.x - rect.x).abs(), (1.0, 0.0)),
        ((rect.right() - from.x).abs(), (-1.0, 0.0)),
        ((from.y - rect.y).abs(), (0.0, 1.0)),
        ((rect.bottom() - from.y).abs(), (0.0, -1.0)),
    ];
    let Some((off, (dx, dy))) = sides.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)) else { return };
    let reach = rect.w.max(rect.h);
    if off > 1.0 || reach <= 0.0 {
        return;
    }
    let to = Point::new(from.x + dx * reach, from.y + dy * reach);
    let cross = |a: Point, b: Point| a.x * b.y - a.y * b.x;
    let less = |a: Point, b: Point| Point::new(a.x - b.x, a.y - b.y);
    let hits = (0..outline.len()).filter_map(|index| {
        let (a, b) = (outline[index], outline[(index + 1) % outline.len()]);
        let facing = cross(less(to, from), less(b, a));
        if facing.abs() < 1e-6 {
            return None;
        }
        let (along, on) = (cross(less(a, from), less(b, a)) / facing, cross(less(a, from), less(to, from)) / facing);
        ((0.0..=1.0).contains(&along) && (0.0..=1.0).contains(&on)).then_some(along)
    });
    let Some(nearest) = hits.min_by(f32::total_cmp) else { return };
    if nearest * reach > 0.5 {
        let hit = from.toward(to, nearest);
        if end {
            points.push(hit);
        } else {
            points.insert(0, hit);
        }
    }
}

/// The outline of a box with corners rounded by `radius`, as the corners of a shape: for a
/// pill, half its height.
#[must_use]
pub fn rounded(rect: Rect, radius: f32) -> Vec<Point> {
    let radius = radius.min(rect.w * 0.5).min(rect.h * 0.5).max(0.0);
    // Each corner's middle, and the quarter turn its arc starts at.
    let corners = [
        (rect.x + radius, rect.y + radius, 2.0),
        (rect.right() - radius, rect.y + radius, 3.0),
        (rect.right() - radius, rect.bottom() - radius, 0.0),
        (rect.x + radius, rect.bottom() - radius, 1.0),
    ];
    let mut points = Vec::with_capacity(36);
    for (x, y, quarter) in corners {
        for step in 0..=8 {
            let angle = (quarter + step as f32 / 8.0) * std::f32::consts::FRAC_PI_2;
            points.push(Point::new(x + radius * angle.cos(), y + radius * angle.sin()));
        }
    }
    points
}

/// The points of an ellipse in `rect`, for a shape that is round but no pill.
#[must_use]
pub fn ellipse(rect: Rect) -> Vec<Point> {
    let center = rect.center();
    (0..32)
        .map(|step| {
            let angle = step as f32 / 32.0 * std::f32::consts::TAU;
            Point::new(center.x + angle.cos() * rect.w * 0.5, center.y + angle.sin() * rect.h * 0.5)
        })
        .collect()
}
