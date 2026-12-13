//! Quadrant charts (`quadrantChart`): points on a square cut in four, each quarter named, the
//! square's two axes running from a low end to a high one.
//!
//! What is read: `title`, `x-axis Low --> High` and `y-axis Low --> High` (or only the low end),
//! `quadrant-1` (top right) to `quadrant-4` (bottom right), points `Name: [0.3, 0.6]` with
//! `radius:`, `color:`, `stroke-color:` and `stroke-width:` after them, and `classDef` with
//! `Name:::class: [x, y]` for points. A point's name is put beside it where it overlaps no other
//! name, no point and no line, and stays inside the square.

use std::collections::HashMap;

use crate::look;
use crate::scene::{Align, Font, Measure, Paint, Point, Rect, Role, Scene, Stroke};
use crate::text;
use crate::{Chart, Source};

/// The most points read: more are left out, and said.
const MOST: usize = 400;
/// How wide the square is at most, and at least.
const SIDE: (f32, f32) = (420.0, 240.0);
/// A point's radius when the text gives none, and the most it may be given.
const DOT: (f32, f32) = (5.0, 24.0);
/// Between a point and its name.
const NAME_GAP: f32 = 5.0;
/// Between the square's edges and what stands inside it.
const INSET: f32 = 10.0;
/// Between the square and the axes' names beside and under it.
const AXIS_GAP: f32 = 10.0;
/// The width an end of the upright axis is wrapped at, beside the square.
const AXIS_WRAP: f32 = 104.0;
/// How a quarter's name is set: large, and quiet.
const QUARTER: Font = Font { size: 15.0, bold: true, mono: false };

/// How a point is drawn, as far as the text says: what it leaves out is the theme's.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Look {
    radius: Option<f32>,
    fill: Option<Paint>,
    stroke: Option<Paint>,
    width: Option<f32>,
}

impl Look {
    /// This look with `other` laid over it: what `other` says wins.
    fn with(self, other: Self) -> Self {
        Self {
            radius: other.radius.or(self.radius),
            fill: other.fill.or(self.fill),
            stroke: other.stroke.or(self.stroke),
            width: other.width.or(self.width),
        }
    }
}

/// A point of the chart.
#[derive(Debug, Clone, PartialEq)]
struct Spot {
    name: String,
    /// Across and up, from 0 to 1.
    at: (f32, f32),
    classes: Vec<String>,
    look: Look,
}

/// A quadrant chart, read.
#[derive(Debug, Default)]
struct Quadrants {
    /// The low and the high end of the axis across.
    x_axis: (String, String),
    /// The low and the high end of the upright axis.
    y_axis: (String, String),
    /// The names of the quarters: top right, top left, bottom left, bottom right.
    quarters: [String; 4],
    spots: Vec<Spot>,
}

/// Reads a quadrant chart.
pub(crate) fn parse(source: &mut Source, title: &mut String) -> Box<dyn Chart> {
    Box::new(read(source, title))
}

/// Reads a quadrant chart, as itself.
fn read(source: &mut Source, title: &mut String) -> Quadrants {
    let mut chart = Quadrants::default();
    let mut classes: HashMap<String, Look> = HashMap::new();
    let lines = std::mem::take(&mut source.lines);
    for line in &lines {
        if let Err(problem) = statement(line.text, &mut chart, &mut classes, title) {
            source.problem(line.number, problem);
        }
    }
    if chart.spots.len() >= MOST {
        source.problem(lines.last().map_or(1, |line| line.number), format!("only the first {MOST} points are drawn"));
    }
    // A point's own look is laid over its classes'.
    for spot in &mut chart.spots {
        let mut look = Look::default();
        for class in &spot.classes {
            look = look.with(classes.get(class).copied().unwrap_or_default());
        }
        spot.look = look.with(spot.look);
    }
    chart
}

/// One line of the chart.
fn statement(
    line: &str,
    chart: &mut Quadrants,
    classes: &mut HashMap<String, Look>,
    title: &mut String,
) -> Result<(), String> {
    let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let rest = rest.trim();
    match word {
        "title" => *title = text::label(rest),
        "x-axis" => chart.x_axis = ends(rest),
        "y-axis" => chart.y_axis = ends(rest),
        "quadrant-1" => chart.quarters[0] = text::label(rest),
        "quadrant-2" => chart.quarters[1] = text::label(rest),
        "quadrant-3" => chart.quarters[2] = text::label(rest),
        "quadrant-4" => chart.quarters[3] = text::label(rest),
        "classDef" => {
            let (names, properties) =
                rest.split_once(char::is_whitespace).ok_or("a classDef needs a name and what it sets")?;
            let look = styles(properties)?;
            for name in names.split(',') {
                classes.insert(name.trim().to_owned(), look);
            }
        }
        _ => {
            if chart.spots.len() >= MOST {
                return Ok(());
            }
            chart.spots.push(spot(line)?);
        }
    }
    Ok(())
}

/// The two ends of an axis: `Low --> High`, or only `Low`.
fn ends(text: &str) -> (String, String) {
    match text.split_once("-->") {
        Some((low, high)) => (text::label(low), text::label(high)),
        None => (text::label(text), String::new()),
    }
}

/// A point: `Name:::class: [x, y] radius: 10, color: #f00`.
fn spot(line: &str) -> Result<Spot, String> {
    let open = line.find('[').ok_or_else(|| format!("did not understand \"{}\"", text::clip(line)))?;
    let close = line[open..].find(']').map(|end| open + end).ok_or("a point's place is never closed")?;
    let named = line[..open].trim_end().strip_suffix(':').ok_or("a point needs a colon before its place")?;
    let mut parts = named.split(":::");
    let name = text::label(parts.next().unwrap_or_default());
    if name.is_empty() {
        return Err("a point needs a name".to_owned());
    }
    let classes = parts.flat_map(|part| part.split(',')).map(|class| class.trim().to_owned()).collect();
    let numbers: Vec<&str> = line[open + 1..close].split(',').map(str::trim).collect();
    let [x, y] = numbers[..] else { return Err("a point's place is two numbers".to_owned()) };
    let coordinate = |text: &str| {
        let value = text.parse::<f32>().ok().filter(|value| value.is_finite());
        let value = value.ok_or_else(|| format!("{} is no number", text::clip(text)))?;
        if (0.0..=1.0).contains(&value) {
            Ok(value)
        } else {
            Err(format!("{name} lies outside the chart: {} is not between 0 and 1", text::clip(text)))
        }
    };
    let at = (coordinate(x)?, coordinate(y)?);
    let look = styles(&line[close + 1..])?;
    Ok(Spot { name, at, classes, look })
}

/// What a point's styles say: `radius: 10, color: #f00, stroke-color: #333, stroke-width: 2px`.
fn styles(text: &str) -> Result<Look, String> {
    let mut look = Look::default();
    for property in text.split(',').map(str::trim).filter(|property| !property.is_empty()) {
        let (name, value) =
            property.split_once(':').ok_or_else(|| format!("did not understand \"{}\"", text::clip(property)))?;
        let value = value.trim();
        let paint = || {
            text::color(value)
                .map(|(r, g, b)| Paint::Rgb(r, g, b))
                .ok_or_else(|| format!("{} is no colour", text::clip(value)))
        };
        let size = || {
            value
                .trim_end_matches("px")
                .trim()
                .parse::<f32>()
                .ok()
                .filter(|size| size.is_finite())
                .ok_or_else(|| format!("{} is no size", text::clip(value)))
        };
        match name.trim() {
            "radius" => look.radius = Some(size()?.clamp(1.0, DOT.1)),
            "color" => look.fill = Some(paint()?),
            "stroke-color" => look.stroke = Some(paint()?),
            "stroke-width" => look.width = Some(size()?.clamp(0.0, 6.0)),
            other => return Err(format!("{} is no style of a point", text::clip(other))),
        }
    }
    Ok(look)
}

/// Whether the stretch from `a` to `b`, level or upright, runs through `rect`.
fn crosses(a: Point, b: Point, rect: Rect) -> bool {
    let span = Rect::new(a.x.min(b.x), a.y.min(b.y), (a.x - b.x).abs(), (a.y - b.y).abs());
    span.x <= rect.right() && rect.x <= span.right() && span.y <= rect.bottom() && rect.y <= span.bottom()
}

/// Where the words of a name may stand, for a point at `at` of radius `radius`, words `size`
/// large: beside it, then over and under it, then aslant, then the same farther out. Each is the
/// box the words take and how they are aligned in it.
fn places(at: Point, radius: f32, (w, h): (f32, f32)) -> Vec<Rect> {
    let mut found = Vec::new();
    for reach in [0.0, 6.0, 14.0] {
        let gap = radius + NAME_GAP + reach;
        found.extend([
            Rect::new(at.x + gap, at.y - h * 0.5, w, h),
            Rect::new(at.x - gap - w, at.y - h * 0.5, w, h),
            Rect::new(at.x - w * 0.5, at.y - gap - h + 2.0, w, h),
            Rect::new(at.x - w * 0.5, at.y + gap - 2.0, w, h),
            Rect::new(at.x + gap * 0.7, at.y - gap * 0.7 - h + 2.0, w, h),
            Rect::new(at.x + gap * 0.7, at.y + gap * 0.7 - 2.0, w, h),
            Rect::new(at.x - gap * 0.7 - w, at.y - gap * 0.7 - h + 2.0, w, h),
            Rect::new(at.x - gap * 0.7 - w, at.y + gap * 0.7 - 2.0, w, h),
        ]);
    }
    found
}

/// What a place for words would cover that it should not: how much of it lies outside `room`
/// or over what is already there, whether it crosses a line, and whether it stands nearer to
/// another of the points `dots` than to its own at `own`, where it would be read as that one's.
fn cost(place: Rect, room: Rect, taken: &[Rect], lines: &[(Point, Point)], own: Option<Point>, dots: &[Point]) -> f32 {
    let over = |other: &Rect| {
        let w = place.right().min(other.right()) - place.x.max(other.x);
        let h = place.bottom().min(other.bottom()) - place.y.max(other.y);
        if w > 0.5 && h > 0.5 { w * h } else { 0.0 }
    };
    let inside = Rect::new(
        place.x.max(room.x),
        place.y.max(room.y),
        (place.right().min(room.right()) - place.x.max(room.x)).max(0.0),
        (place.bottom().min(room.bottom()) - place.y.max(room.y)).max(0.0),
    );
    // Less than a pixel of it outside is rounding, not leaving.
    let outside = (place.w * place.h - inside.w * inside.h).max(0.0);
    let outside = if outside < 1.0 { 0.0 } else { outside };
    let crossed = lines.iter().filter(|(a, b)| crosses(*a, *b, place.grown(1.0))).count() as f32;
    // How far a point is from the nearest of the place's edges.
    let gap = |point: Point| {
        let dx = (place.x - point.x).max(point.x - place.right()).max(0.0);
        let dy = (place.y - point.y).max(point.y - place.bottom()).max(0.0);
        dx.hypot(dy)
    };
    let astray = own.is_some_and(|own| dots.iter().any(|dot| *dot != own && gap(*dot) + 2.0 < gap(own)));
    // Leaving the square is worst; then lying on other words or points; then standing nearer
    // another point; then crossing a line, which a plate under the words hides.
    outside * 8.0 + taken.iter().map(over).sum::<f32>() * 4.0 + if astray { 400.0 } else { 0.0 } + crossed * 60.0
}

impl Chart for Quadrants {
    fn layout(&self, measure: &dyn Measure, width: f32) -> Scene {
        let mut scene = Scene::default();
        let quiet = self.quarters.iter().all(String::is_empty)
            && self.spots.is_empty()
            && [&self.x_axis.0, &self.x_axis.1, &self.y_axis.0, &self.y_axis.1].iter().all(|end| end.is_empty());
        if quiet {
            return scene;
        }
        // The upright axis's ends stand level, beside the square, in a column of their own.
        let y_ends = [&self.y_axis.0, &self.y_axis.1]
            .map(|end| if end.is_empty() { (0.0, 0.0) } else { measure.text(end, Font::SMALL, Some(AXIS_WRAP)) });
        let column = y_ends.iter().map(|size| size.0).fold(0.0_f32, f32::max).ceil();
        let left = if column > 0.0 { column + AXIS_GAP } else { 0.0 };
        let side = (if width.is_finite() { width - left } else { SIDE.0 }).clamp(SIDE.1, SIDE.0).round();
        let plot = Rect::new(left.round(), 0.0, side, side);
        let middle = plot.center();
        let half = (side * 0.5).round();

        // The square, cut in four.
        scene.rect(plot, look::RADIUS, Role::Group, look::guide());
        let cuts = [
            (Point::new(plot.x + half, plot.y), Point::new(plot.x + half, plot.bottom())),
            (Point::new(plot.x, plot.y + half), Point::new(plot.right(), plot.y + half)),
        ];
        for (a, b) in cuts {
            scene.line(vec![a, b], look::guide());
        }

        // Where each point is, and the room its dot takes.
        let dots: Vec<(Point, f32)> = self
            .spots
            .iter()
            .map(|spot| {
                let at = Point::new(plot.x + spot.at.0 * side, plot.bottom() - spot.at.1 * side);
                (at, spot.look.radius.unwrap_or(DOT.0))
            })
            .collect();
        let mut taken: Vec<Rect> =
            dots.iter().map(|(at, radius)| Rect::around(*at, (2.0 * radius, 2.0 * radius)).grown(2.0)).collect();

        // Each quarter's name: at the middle of its outer edge, or where no point is beside it.
        let quarters = [
            Rect::new(plot.x + half, plot.y, side - half, half),
            Rect::new(plot.x, plot.y, half, half),
            Rect::new(plot.x, plot.y + half, half, side - half),
            Rect::new(plot.x + half, plot.y + half, side - half, side - half),
        ];
        let wrap = half - 2.0 * INSET;
        for (number, (name, quarter)) in self.quarters.iter().zip(quarters).enumerate() {
            if name.is_empty() {
                continue;
            }
            let (w, h) = measure.text(name, QUARTER, Some(wrap));
            let top = number < 2;
            let outer = if top { quarter.y + INSET } else { quarter.bottom() - INSET - h };
            let inner = if top { quarter.bottom() - INSET - h } else { quarter.y + INSET };
            let x_middle = quarter.center().x - w * 0.5;
            let x_outer = if number == 0 || number == 3 { quarter.right() - INSET - w } else { quarter.x + INSET };
            let candidates = if self.spots.is_empty() {
                vec![Rect::around(quarter.center(), (w, h))]
            } else {
                vec![
                    Rect::new(x_middle, outer, w, h),
                    Rect::new(x_outer, outer, w, h),
                    Rect::new(x_middle, inner, w, h),
                    Rect::new(x_outer, inner, w, h),
                    Rect::around(quarter.center(), (w, h)),
                ]
            };
            let room = quarter.grown(-INSET * 0.5);
            let best = candidates
                .iter()
                .copied()
                .min_by(|a, b| {
                    cost(*a, room, &taken, &[], None, &[]).total_cmp(&cost(*b, room, &taken, &[], None, &[]))
                })
                .unwrap_or_else(|| Rect::around(quarter.center(), (w, h)));
            let at = Point::new(best.center().x.round(), best.y.round());
            scene.text_at(at, (Align::Middle, Align::Start), name, QUARTER, Role::Faint, Some(wrap));
            // Points' names keep farther from a quarter's name than from each other.
            taken.push(best.grown(8.0));
        }

        // The axes' names: across under the square, upright beside it.
        let under = plot.bottom() + AXIS_GAP;
        let (low, high) = (&self.x_axis.0, &self.x_axis.1);
        if high.is_empty() {
            scene.text_at(
                Point::new(middle.x, under),
                (Align::Middle, Align::Start),
                low,
                Font::SMALL,
                Role::Muted,
                None,
            );
        } else {
            scene.text_at(Point::new(plot.x, under), (Align::Start, Align::Start), low, Font::SMALL, Role::Muted, None);
            let at = Point::new(plot.right(), under);
            scene.text_at(at, (Align::End, Align::Start), high, Font::SMALL, Role::Muted, None);
        }
        let beside = plot.x - AXIS_GAP;
        let (low, high) = (&self.y_axis.0, &self.y_axis.1);
        let wrap = Some(AXIS_WRAP);
        if high.is_empty() {
            scene.text_at(
                Point::new(beside, middle.y),
                (Align::End, Align::Middle),
                low,
                Font::SMALL,
                Role::Muted,
                wrap,
            );
        } else {
            let at = Point::new(beside, plot.bottom());
            scene.text_at(at, (Align::End, Align::End), low, Font::SMALL, Role::Muted, wrap);
            scene.text_at(Point::new(beside, plot.y), (Align::End, Align::Start), high, Font::SMALL, Role::Muted, wrap);
        }

        // Where each name fits best, each placed after the ones before it.
        let room = plot.grown(-4.0);
        let lines: Vec<(Point, Point)> = cuts.to_vec();
        let centers: Vec<Point> = dots.iter().map(|(at, _)| *at).collect();
        let mut named = Vec::with_capacity(self.spots.len());
        for (spot, (at, radius)) in self.spots.iter().zip(&dots) {
            let words = measure.text(&spot.name, Font::SMALL, Some(look::WRAP));
            // Its own dot is no obstacle to its name.
            let own = Rect::around(*at, (2.0 * radius, 2.0 * radius)).grown(2.0);
            let others: Vec<Rect> = taken.iter().copied().filter(|rect| *rect != own).collect();
            let best = places(*at, *radius, words)
                .into_iter()
                .map(|place| (cost(place, room, &others, &lines, Some(*at), &centers), place))
                .fold(None, |best: Option<(f32, Rect)>, (score, place)| match best {
                    Some((low, _)) if low <= score => best,
                    _ => Some((score, place)),
                });
            let Some((_, place)) = best else { continue };
            let place = Rect::new(place.x.round(), place.y.round(), place.w, place.h);
            taken.push(place.grown(2.0));
            named.push((spot, place));
        }
        // A name that crosses a line stands on a plate of the square's ground, which breaks it.
        for (_, place) in &named {
            if lines.iter().any(|(a, b)| crosses(*a, *b, place.grown(1.0))) {
                scene.rect(place.grown(2.0), 3.0, Role::Group, Stroke::NONE);
            }
        }
        for (spot, (at, radius)) in self.spots.iter().zip(&dots) {
            let fill = spot.look.fill.unwrap_or(Paint::Role(Role::Solid));
            let stroke = match (spot.look.stroke, spot.look.width) {
                (_, Some(width)) if width <= 0.0 => Stroke::NONE,
                (stroke, width) => Stroke::new(stroke.unwrap_or(Paint::Role(Role::Canvas)), width.unwrap_or(1.5)),
            };
            scene.rect(Rect::around(*at, (2.0 * radius, 2.0 * radius)), *radius, fill, stroke);
        }
        for (spot, place) in named {
            let at = Point::new(place.x, place.y);
            scene.text_at(at, (Align::Start, Align::Start), &spot.name, Font::SMALL, Role::Ink, Some(look::WRAP));
        }
        scene
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Item, Roughly};

    fn parsed(text: &str) -> (Quadrants, String, Vec<crate::Problem>) {
        let lines: Vec<crate::Line> = text
            .lines()
            .enumerate()
            .skip(1)
            .filter(|(_, line)| !line.trim().is_empty())
            .map(|(index, line)| crate::Line { number: index + 1, indent: 0, text: line.trim() })
            .collect();
        let mut source = Source { header: "", lines, problems: Vec::new() };
        let mut title = String::new();
        let chart = read(&mut source, &mut title);
        (chart, title, source.problems)
    }

    /// Each piece of words in the scene, and the box it takes.
    fn words(scene: &Scene) -> Vec<(String, Rect)> {
        scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Text { text, .. } => {
                    let mut one = Scene::default();
                    one.items.push(item.clone());
                    Some((text.clone(), one.bounds(&Roughly)?))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn every_statement_is_read() {
        let (chart, title, problems) = parsed(
            "quadrantChart\n title Reach and engagement\n x-axis Low Reach --> High Reach\n y-axis Low Engagement\n \
             quadrant-1 We should expand\n quadrant-2 Need to promote\n quadrant-3 Re-evaluate\n quadrant-4 May be improved\n \
             Campaign A: [0.3, 0.6]\n Point B:::hot: [0.9, 0.0] radius: 12, color: #ff3300\n \
             \"Point: C\": [0.7, 0.2] stroke-color: #10f0f0, stroke-width: 5px\n classDef hot color: #109060, radius : 20, stroke-color: #310085",
        );
        assert_eq!(problems, []);
        assert_eq!(title, "Reach and engagement");
        assert_eq!(chart.x_axis, ("Low Reach".to_owned(), "High Reach".to_owned()));
        assert_eq!(chart.y_axis, ("Low Engagement".to_owned(), String::new()));
        assert_eq!(chart.quarters[0], "We should expand");
        assert_eq!(chart.quarters[3], "May be improved");
        let names: Vec<(&str, (f32, f32))> = chart.spots.iter().map(|spot| (spot.name.as_str(), spot.at)).collect();
        assert_eq!(names, [("Campaign A", (0.3, 0.6)), ("Point B", (0.9, 0.0)), ("Point: C", (0.7, 0.2))]);
        // Its own look wins over its class's; what it does not say comes from the class.
        let b = &chart.spots[1].look;
        assert_eq!(
            (b.radius, b.fill, b.stroke),
            (Some(12.0), Some(Paint::Rgb(255, 51, 0)), Some(Paint::Rgb(49, 0, 133)))
        );
        assert_eq!(chart.spots[2].look.width, Some(5.0));
    }

    #[test]
    fn what_makes_no_sense_is_said_and_the_rest_drawn() {
        let (chart, _, problems) = parsed(
            "quadrantChart\n A: [0.5]\n B: [2, 0.5]\n C: [x, 0.1]\n D [0.1, 0.1]\n E: [0.1, 0.1] size: 4\n F: [0.1, 0.2\n \
             G: [0.2, 0.3] color: nothing\n nonsense\n classDef lonely\n H: [0.4, 0.4]",
        );
        assert_eq!(problems.iter().map(|problem| problem.line).collect::<Vec<_>>(), [2, 3, 4, 5, 6, 7, 8, 9, 10]);
        assert_eq!(chart.spots.len(), 1);
        // Hostile input never gives a size that is no number.
        for odd in ["", ":", "[", "]", "x-axis", "x-axis -->", ": [0,0]", "é: [1e-40, 1] radius: 1e39", "Q: [NaN, 0]"]
        {
            let (chart, _, _) = parsed(&format!("quadrantChart\n {odd}\n quadrant-1 \u{202e}x"));
            for width in [f32::NAN, -5.0, 0.0, 1e9] {
                let scene = chart.layout(&Roughly, width);
                let bounds = scene.bounds(&Roughly).unwrap();
                assert!(bounds.w.is_finite() && bounds.h.is_finite() && bounds.w <= 1000.0, "{odd}");
            }
        }
        let many = (0..5000).fold(String::from("quadrantChart\n"), |text, n| {
            text + &format!("P{n}: [{}, {}]\n", (n % 97) as f32 / 97.0, (n % 89) as f32 / 89.0)
        });
        let chart = crate::parse(&many).unwrap();
        assert!(!chart.problems.is_empty());
        assert!(chart.layout(&Roughly, 720.0).width.is_finite());
        assert_eq!(crate::parse("quadrantChart").unwrap().layout(&Roughly, 720.0).items.len(), 0);
    }

    #[test]
    fn names_stand_apart_and_inside_the_square() {
        // Points close together, at the edges and in the corners.
        let text = "quadrantChart\n x-axis Effort --> More effort\n y-axis Low value --> High value\n quadrant-1 Big bets\n \
                    quadrant-2 Quick wins\n quadrant-3 Fill-ins\n quadrant-4 Money pits\n Alpha: [0.5, 0.5]\n Beta: [0.52, 0.5]\n \
                    Gamma: [0.5, 0.52]\n Delta: [0.0, 0.0]\n Epsilon: [1.0, 1.0]\n Zeta: [1.0, 0.0]\n Eta: [0.25, 0.75]";
        let chart = crate::parse(text).unwrap();
        assert_eq!(chart.problems, []);
        let scene = chart.layout(&Roughly, 720.0);
        let all = Rect::new(0.0, 0.0, scene.width, scene.height);
        assert!(all.holds(scene.bounds(&Roughly).unwrap(), 0.01));
        let found = words(&scene);
        assert_eq!(found.len(), 4 + 4 + 7);
        for (index, (text, rect)) in found.iter().enumerate() {
            for (other, there) in &found[index + 1..] {
                assert!(!rect.overlaps(*there), "{text} overlaps {other}");
            }
        }
        // The points' names lie in the square.
        let Some(Item::Rect { rect: square, .. }) = scene.items.iter().find(|item| matches!(item, Item::Rect { .. }))
        else {
            panic!("no square")
        };
        for (text, rect) in
            found.iter().filter(|(text, _)| text.len() <= 7 && text.chars().next().is_some_and(char::is_uppercase))
        {
            if ["Alpha", "Beta", "Gamma", "Delta", "Epsilon", "Zeta", "Eta"].contains(&text.as_str()) {
                assert!(square.holds(*rect, 0.01), "{text} leaves the square: {rect:?}");
            }
        }
    }

    #[test]
    fn the_samples_read_without_a_problem() {
        for text in [
            include_str!("../samples/quadrant-1-roadmap.mmd"),
            include_str!("../samples/quadrant-2-tiny.mmd"),
            include_str!("../samples/quadrant-3-styled.mmd"),
            include_str!("../samples/quadrant-4-crowded.mmd"),
        ] {
            let chart = crate::parse(text).unwrap();
            assert_eq!(chart.problems, [], "{text}");
            let scene = chart.layout(&Roughly, 760.0);
            let all = Rect::new(0.0, 0.0, scene.width, scene.height);
            assert!(all.holds(scene.bounds(&Roughly).unwrap(), 0.01));
        }
    }
}
