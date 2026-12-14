//! Draws what `atroxabot-diagram` lays out. A [`Scene`] of boxes, lines and words is turned into
//! a [`Picture`] once: its words laid out, its curves and dashes cut into straight stretches.
//! Drawing it then costs a quad for each of those and nothing more, however often it is drawn.
//! The scene names what each colour is for; the theme's colour for it is looked up as it is
//! drawn, so a picture follows the theme without being made again.

use atroxabot_diagram::{Align, Dash, Font, Item, Measure, Paint, Point, Role, Scene, Stroke};

use crate::paint::{Color, Painter, Rect, mix};
use crate::text::{self, FontId, Fonts, Style, TextLayout};
use crate::theme::Palette;

/// How long a dash and the gap after it are, in line widths, and the least each is in pixels.
const DASH: ((f32, f32), (f32, f32)) = ((3.6, 3.6), (4.5, 4.5));
/// How far apart the dots of a dotted line are: in line widths, and at least in pixels.
const DOTS: (f32, f32) = (3.0, 4.0);
/// How many straight stretches a rounded corner is cut into when its outline is dashed.
const CORNER: usize = 6;
/// How many marks a picture may be made of before its dashed and dotted lines are drawn whole:
/// a dash is a mark of its own, and a diagram far larger than any that is read would be made
/// of millions.
const DASHED: usize = 24_000;
/// How strongly the parts past the theme's colours are drawn, by turns, as a share of the way
/// from the canvas to the text.
const PAST: [f32; 2] = [0.5, 0.26];
/// How much of a part's colour shows where it is drawn faint.
const SOFT: f32 = 0.42;
/// How much of a colour shows where it is laid as a ground.
const WASH: f32 = 0.14;
/// How much of a part's colour shows in the ground of a group.
const TINT: f32 = 0.09;

/// How a diagram's words are set, `zoom` times their size.
fn style(font: Font, zoom: f32) -> Style {
    let face = match (font.mono, font.bold) {
        (true, _) => FontId::MONO,
        (false, true) => FontId::SEMIBOLD,
        (false, false) => FontId::REGULAR,
    };
    Style { font: face, size: font.size * zoom, line_height: 1.4 }
}

/// Measures a diagram's words as [`Picture`] draws them.
pub struct Measurer<'a> {
    /// The fonts they are drawn in.
    pub fonts: &'a Fonts,
    /// Physical pixels per logical pixel.
    pub scale: f32,
}

impl Measure for Measurer<'_> {
    fn text(&self, text: &str, font: Font, wrap: Option<f32>) -> (f32, f32) {
        let layout = TextLayout::new(self.fonts, text, style(font, 1.0), wrap, self.scale);
        (layout.width(), layout.height())
    }
}

/// One thing a picture draws: what one call to the painter takes.
enum Mark {
    /// A rounded box, with a border inside its edge if `border` is more than nothing.
    Box { rect: Rect, radius: f32, fill: Paint, border: f32, stroke: Paint },
    /// A straight stretch of a line.
    Line { a: (f32, f32), b: (f32, f32), width: f32, paint: Paint },
    /// A filled convex shape.
    Shape { points: Vec<(f32, f32)>, paint: Paint },
    /// A sector of a ring.
    Arc { center: (f32, f32), radius: f32, thickness: f32, start: f32, sweep: f32, paint: Paint },
    /// Words, by their place in [`Picture::words`]: where their box starts, and how wide the
    /// box is that each of their lines is centred in, if they are centred.
    Words { layout: usize, at: (f32, f32), centred: Option<f32>, paint: Paint },
}

/// A diagram ready to be drawn.
pub struct Picture {
    /// How large it is, in logical pixels.
    pub size: (f32, f32),
    marks: Vec<Mark>,
    /// For each mark, where it starts and ends from the picture's top: what is out of view is
    /// passed over by this alone.
    spans: Vec<(f32, f32)>,
    words: Vec<TextLayout>,
}

impl Picture {
    /// Makes `scene` ready to be drawn `zoom` times its size, on a screen of `scale` physical
    /// pixels per logical one.
    #[must_use]
    pub fn new(fonts: &Fonts, scale: f32, scene: &Scene, zoom: f32) -> Self {
        let at = |point: Point| (point.x * zoom, point.y * zoom);
        let mut picture = Self {
            size: (scene.width * zoom, scene.height * zoom),
            marks: Vec::new(),
            spans: Vec::new(),
            words: Vec::new(),
        };
        for item in &scene.items {
            match item {
                Item::Rect { rect, radius, fill, stroke } => {
                    let rect = Rect::new(rect.x * zoom, rect.y * zoom, rect.w * zoom, rect.h * zoom);
                    let radius = radius.max(0.0) * zoom;
                    let width = if stroke.paint == Paint::None { 0.0 } else { stroke.width.max(0.0) * weight(zoom) };
                    if stroke.dash == Dash::Solid || width <= 0.0 {
                        // The scene's line is centred on the box's edge; the painter's lies inside it.
                        let half = width * 0.5;
                        let rect = Rect::new(rect.x - half, rect.y - half, rect.w + width, rect.h + width);
                        let radius = if radius > 0.0 { radius + half } else { 0.0 };
                        picture.add(Mark::Box { rect, radius, fill: *fill, border: width, stroke: stroke.paint });
                    } else {
                        picture.add(Mark::Box { rect, radius, fill: *fill, border: 0.0, stroke: Paint::None });
                        picture.stroke(&outline(rect, radius), *stroke, zoom);
                    }
                }
                Item::Polygon { points, fill, stroke } => {
                    let mut points: Vec<(f32, f32)> = points.iter().copied().map(at).collect();
                    if *fill != Paint::None {
                        picture.add(Mark::Shape { points: points.clone(), paint: *fill });
                    }
                    points.extend(points.first().copied());
                    picture.stroke(&points, *stroke, zoom);
                }
                Item::Line { points, stroke } => {
                    let points: Vec<(f32, f32)> = points.iter().copied().map(at).collect();
                    picture.stroke(&points, *stroke, zoom);
                }
                Item::Sector { center, radius, inner, start, sweep, fill } => picture.add(Mark::Arc {
                    center: at(*center),
                    radius: radius * zoom,
                    thickness: (radius - inner.clamp(0.0, *radius)) * zoom,
                    start: *start,
                    sweep: *sweep,
                    paint: *fill,
                }),
                Item::Text { at: point, align, text, font, paint, wrap } => {
                    let layout = TextLayout::new(fonts, text, style(*font, zoom), wrap.map(|wrap| wrap * zoom), scale);
                    let (w, h) = (layout.width(), layout.height());
                    let back = |align: Align, size: f32| match align {
                        Align::Start => 0.0,
                        Align::Middle => size * 0.5,
                        Align::End => size,
                    };
                    let (x, y) = at(*point);
                    picture.words.push(layout);
                    picture.add(Mark::Words {
                        layout: picture.words.len() - 1,
                        at: (x - back(align.0, w), y - back(align.1, h)),
                        centred: (align.0 == Align::Middle).then_some(w),
                        paint: *paint,
                    });
                }
            }
        }
        picture
    }

    /// Adds `mark` over what is there.
    fn add(&mut self, mark: Mark) {
        let span = match &mark {
            Mark::Box { rect, .. } => (rect.y, rect.bottom()),
            Mark::Line { a, b, width, .. } => (a.1.min(b.1) - width, a.1.max(b.1) + width),
            Mark::Shape { points, .. } => {
                points.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(top, bottom), point| {
                    (top.min(point.1), bottom.max(point.1))
                })
            }
            Mark::Arc { center, radius, .. } => (center.1 - radius, center.1 + radius),
            Mark::Words { layout, at, .. } => (at.1, at.1 + self.words.get(*layout).map_or(0.0, TextLayout::height)),
        };
        self.marks.push(mark);
        self.spans.push(span);
    }

    /// The line through `points`, as the stretches it is drawn with.
    fn stroke(&mut self, points: &[(f32, f32)], stroke: Stroke, zoom: f32) {
        let zoom = weight(zoom);
        let width = stroke.width * zoom;
        if stroke.paint == Paint::None || width <= 0.0 || points.len() < 2 {
            return;
        }
        let paint = stroke.paint;
        let dash = if self.marks.len() < DASHED { stroke.dash } else { Dash::Solid };
        match dash {
            Dash::Solid => {
                for pair in points.windows(2) {
                    if pair[0] != pair[1] {
                        self.add(Mark::Line { a: pair[0], b: pair[1], width, paint });
                    }
                }
            }
            Dash::Dashed => {
                // A dash's round ends reach half its width past it: it is drawn that much shorter.
                let (on, off) = ((DASH.0.0 * width).max(DASH.1.0 * zoom), (DASH.0.1 * width).max(DASH.1.1 * zoom));
                dashes(points, ((on - width).max(0.5), off + width), |a, b| {
                    self.add(Mark::Line { a, b, width, paint });
                });
            }
            Dash::Dotted => {
                let apart = (DOTS.0 * width).max(DOTS.1 * zoom);
                let width = width * 1.3;
                dashes(points, (0.0, apart), |a, _| self.add(Mark::Line { a, b: a, width, paint }));
            }
        }
    }

    /// Draws it with its top left at `origin`, on `canvas`: the colour that lies under it, which
    /// must be opaque, as every colour of the diagram is mixed from it.
    pub fn draw(&self, p: &mut Painter, origin: (f32, f32), canvas: Color) {
        let shown = p.clip().intersect(Rect::new(origin.0, origin.1, self.size.0, self.size.1));
        if shown.w <= 0.0 || shown.h <= 0.0 {
            return;
        }
        let inks = Inks { theme: p.theme, canvas };
        let moved = |point: (f32, f32)| (origin.0 + point.0, origin.1 + point.1);
        let mut corners = Vec::new();
        let (top, bottom) = (shown.y - origin.1, shown.bottom() - origin.1);
        for (mark, span) in self.marks.iter().zip(&self.spans) {
            if span.1 < top || span.0 > bottom {
                continue;
            }
            match mark {
                Mark::Box { rect, radius, fill, border, stroke } => {
                    let rect = Rect::new(origin.0 + rect.x, origin.1 + rect.y, rect.w, rect.h);
                    let fill = inks.of(*fill);
                    match (fill, inks.of(*stroke).filter(|_| *border > 0.0)) {
                        (fill, Some(stroke)) => p.bordered(rect, fill.unwrap_or([0.0; 4]), *radius, *border, stroke),
                        (Some(fill), None) => p.rect(rect, fill, *radius),
                        (None, None) => {}
                    }
                }
                Mark::Line { a, b, width, paint } => {
                    if let Some(color) = inks.of(*paint) {
                        p.line(moved(*a), moved(*b), *width, color);
                    }
                }
                Mark::Shape { points, paint } => {
                    if let Some(color) = inks.of(*paint) {
                        corners.clear();
                        corners.extend(points.iter().copied().map(moved));
                        p.convex(&corners, color);
                    }
                }
                Mark::Arc { center, radius, thickness, start, sweep, paint } => {
                    if let Some(color) = inks.of(*paint) {
                        p.arc(moved(*center), (*radius, *thickness), (*start, *sweep), 0.0, color);
                    }
                }
                Mark::Words { layout, at, centred, paint } => {
                    let (Some(color), Some(layout)) = (inks.of(*paint), self.words.get(*layout)) else { continue };
                    let (x, y) = moved(*at);
                    match centred {
                        Some(width) => p.text_aligned(layout, x, y, text::Align::Center, *width, color),
                        None => p.text(layout, x, y, color),
                    }
                }
            }
        }
    }
}

/// The colour of three bytes, whole.
fn rgb(r: u8, g: u8, b: u8) -> Color {
    [f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0, 1.0]
}

/// How much heavier lines are in a picture drawn `zoom` times its size: as much as it is larger,
/// and never lighter than at its own size. A slanted line thinner than a pixel breaks into steps,
/// and a dash shorter than it is wide is a smudge.
fn weight(zoom: f32) -> f32 {
    zoom.max(1.0)
}

/// The theme's colour for each thing a diagram paints, on a canvas.
struct Inks {
    theme: Palette,
    canvas: Color,
}

impl Inks {
    /// The colour `paint` stands for: opaque, so that shapes may overlap. `None` for nothing.
    fn of(&self, paint: Paint) -> Option<Color> {
        let t = &self.theme;
        // So much of the way from the canvas to the text: the greys everything is drawn in.
        let tone = |share: f32| self.over(t.text, share);
        Some(match paint {
            Paint::None => return None,
            Paint::Rgb(r, g, b) => rgb(r, g, b),
            Paint::Wash(r, g, b) => self.over(rgb(r, g, b), WASH),
            Paint::Role(role) => match role {
                Role::Ink => self.over(t.text, t.text[3]),
                Role::Muted => self.over(t.text_muted, t.text_muted[3]),
                Role::Faint => self.over(t.text_faint, t.text_faint[3]),
                Role::Stroke => tone(0.36),
                Role::Edge => tone(0.5),
                Role::Grid => tone(0.15),
                Role::Node => tone(0.075),
                Role::Group => tone(0.03),
                Role::Canvas | Role::OnSolid => self.canvas,
                Role::Solid => tone(0.88),
                Role::Good => self.over(t.positive, t.positive[3]),
                Role::Bad => self.over(t.danger, t.danger[3]),
                Role::Part(nth) => self.part(nth),
                Role::Soft(nth) => self.over(self.part(nth), SOFT),
                Role::Tint(nth) => self.over(self.part(nth), TINT),
            },
        })
    }

    /// The colour of the nth part: one of the theme's, and past those a grey, by turns a
    /// stronger and a fainter one, since a colour made up for it would say nothing.
    fn part(&self, nth: u8) -> Color {
        let colours = &self.theme.chart;
        match colours.get(usize::from(nth)) {
            Some(colour) => self.over(*colour, colour[3]),
            None => self.over(self.theme.text, PAST[usize::from(nth) % PAST.len()]),
        }
    }

    /// `color` laid over the canvas, `share` of it showing.
    fn over(&self, color: Color, share: f32) -> Color {
        mix(self.canvas, [color[0], color[1], color[2], 1.0], share)
    }
}

/// The outline of a box with rounded corners, as a closed line: its corners cut into stretches.
fn outline(rect: Rect, radius: f32) -> Vec<(f32, f32)> {
    let radius = radius.min(rect.w * 0.5).min(rect.h * 0.5).max(0.0);
    // Each corner's centre, and the quarter turn it starts at, clockwise from the top left.
    let corners = [
        (rect.x + radius, rect.y + radius, 2.0),
        (rect.right() - radius, rect.y + radius, 3.0),
        (rect.right() - radius, rect.bottom() - radius, 0.0),
        (rect.x + radius, rect.bottom() - radius, 1.0),
    ];
    let mut points = Vec::with_capacity(4 * (CORNER + 1) + 1);
    for (x, y, quarter) in corners {
        let steps = if radius > 0.0 { CORNER } else { 0 };
        for step in 0..=steps {
            let angle = (quarter + step as f32 / CORNER as f32) * std::f32::consts::FRAC_PI_2;
            points.push((x + radius * angle.cos(), y + radius * angle.sin()));
        }
    }
    points.extend(points.first().copied());
    points
}

/// Walks the line through `points` and calls `dash` with the two ends of every dash on it:
/// `on` long with `off` between them, in a rhythm that goes on around its bends.
fn dashes(points: &[(f32, f32)], (on, off): (f32, f32), mut dash: impl FnMut((f32, f32), (f32, f32))) {
    let period = on + off;
    if period <= 0.01 || !period.is_finite() {
        return;
    }
    // How far into the rhythm the walk is. A dash of no length is a dot at its start.
    let mut phase = 0.0_f32;
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let length = (b.0 - a.0).hypot(b.1 - a.1);
        if length <= 0.0 || !length.is_finite() {
            continue;
        }
        let at = |walked: f32| (a.0 + (b.0 - a.0) * walked / length, a.1 + (b.1 - a.1) * walked / length);
        let mut walked = 0.0_f32;
        while walked < length {
            if phase <= 0.0 && on <= 0.0 {
                dash(at(walked), at(walked));
            }
            let (until, drawn) = if phase < on { (on, true) } else { (period, false) };
            let run = (until - phase).min(length - walked);
            if drawn && run > 0.0 {
                dash(at(walked), at(walked + run));
            }
            walked += run;
            phase += run;
            if phase >= period - 1e-3 {
                phase = 0.0;
            } else if run <= 0.0 {
                // Never stands still, whatever the numbers are.
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::ImageAtlas;
    use crate::text::GlyphAtlas;
    use crate::theme::Scheme;

    #[test]
    fn dashes_keep_their_rhythm_around_a_bend() {
        let bent = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)];
        let mut drawn = Vec::new();
        dashes(&bent, (4.0, 2.0), |a, b| drawn.push((a, b)));
        // 4 on, 2 off, 4 on that ends at the bend, 2 off, 4 on, 2 off, and the 2 that are left.
        let expected = [
            ((0.0, 0.0), (4.0, 0.0)),
            ((6.0, 0.0), (10.0, 0.0)),
            ((10.0, 2.0), (10.0, 6.0)),
            ((10.0, 8.0), (10.0, 10.0)),
        ];
        assert_eq!(drawn.len(), expected.len(), "{drawn:?}");
        for (got, want) in drawn.iter().zip(expected) {
            let near = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01;
            assert!(near(got.0, want.0) && near(got.1, want.1), "{drawn:?}");
        }
        let mut dots = 0;
        dashes(&bent, (0.0, 5.0), |a, b| {
            assert_eq!(a, b);
            dots += 1;
        });
        assert_eq!(dots, 4, "at 0, 5, 10 and 15 along it");
        // Numbers that are none draw nothing, and end.
        for odd in [(0.0, 0.0), (f32::NAN, 1.0), (f32::INFINITY, 1.0), (-4.0, 2.0)] {
            dashes(&bent, odd, |_, _| {});
        }
        dashes(&[(0.0, 0.0), (f32::NAN, 4.0), (f32::INFINITY, 0.0)], (4.0, 2.0), |_, _| {});
    }

    #[test]
    fn a_scene_is_drawn_as_quads_in_the_themes_colours() {
        let fonts = Fonts::load();
        let diagram = atroxabot_diagram::parse(
            "flowchart LR\n A[Start] -->|go| B{Sure?}\n B -.-> C[(Store)]\n style C fill:#3366ff,stroke-dasharray:4",
        )
        .expect("a flowchart");
        let scene = diagram.layout(&Measurer { fonts: &fonts, scale: 1.0 }, 700.0);
        let picture = Picture::new(&fonts, 1.0, &scene, 1.0);
        assert!(picture.size.0 > 200.0 && picture.size.1 > 60.0, "{:?}", picture.size);
        let twice = Picture::new(&fonts, 1.0, &scene, 2.0);
        assert!((twice.size.0 - 2.0 * picture.size.0).abs() < 0.01 && twice.marks.len() == picture.marks.len());

        let (mut atlas, mut images, mut instances) = (GlyphAtlas::default(), ImageAtlas::default(), Vec::new());
        let palette = Scheme::Black.palette();
        let view = Rect::new(0.0, 0.0, 800.0, 600.0);
        let mut p = Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, palette);
        picture.draw(&mut p, (20.0, 20.0), palette.bg);
        let drawn = instances.len();
        assert!(drawn > picture.marks.len(), "words and shapes are several quads each");
        // The colour the text asked for is drawn as it is, and nothing lets the canvas through.
        let blue = [0.2, 0.4, 1.0, 1.0];
        let near = |a: Color, b: Color| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01);
        assert!(instances.iter().any(|quad| near(quad.color, blue)));
        assert!(instances.iter().filter(|quad| quad.params[3] >= 5.0).all(|quad| quad.color[3] >= 1.0));
        // Out of view, it costs nothing.
        let mut p = Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, palette);
        picture.draw(&mut p, (20.0, 900.0), palette.bg);
        assert!(instances.is_empty());
    }

    /// Two thousand dashed messages among a hundred: the most a reply could ask to have drawn.
    fn dashed_messages() -> String {
        (0..1990).fold(String::from("sequenceDiagram\n"), |mut text, n| {
            let _ = std::fmt::Write::write_fmt(&mut text, format_args!(" p{} -->> p{}: x\n", n % 100, (n * 37) % 100));
            text
        })
    }

    #[test]
    fn a_picture_far_larger_than_the_view_is_made_and_drawn_within_bounds() {
        let fonts = Fonts::load();
        // A dash each a mark of its own, they would be over a million marks.
        let scene = atroxabot_diagram::parse(&dashed_messages())
            .expect("a diagram")
            .layout(&Measurer { fonts: &fonts, scale: 1.0 }, 700.0);
        let mut picture = Picture::new(&fonts, 1.0, &scene, 1.0);
        assert!(picture.marks.len() < 3 * DASHED, "{} marks", picture.marks.len());
        // What is passed over as out of view is what would have drawn nothing: a band of it is
        // drawn the same when nothing is passed over.
        let palette = Scheme::Black.palette();
        let view = Rect::new(0.0, 0.0, 900.0, 500.0);
        let band = |picture: &Picture| {
            let (mut atlas, mut images, mut instances) = (GlyphAtlas::default(), ImageAtlas::default(), Vec::new());
            let mut p = Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, palette);
            picture.draw(&mut p, (-300.0, -200.0), palette.bg);
            instances.iter().map(|quad| format!("{quad:?}")).collect::<Vec<_>>()
        };
        let passed_over = band(&picture);
        picture.spans.fill((f32::NEG_INFINITY, f32::INFINITY));
        let all = band(&picture);
        assert!(
            passed_over.len() > 10 && passed_over == all,
            "{} quads, {} with nothing passed over",
            passed_over.len(),
            all.len()
        );
    }

    #[test]
    fn chart_colours_are_seen() {
        // How bright a colour is, as the eye weighs red, green and blue.
        let light = |colour: Color| {
            let linear = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
            0.2126 * linear(colour[0]) + 0.7152 * linear(colour[1]) + 0.0722 * linear(colour[2])
        };
        let contrast = |a: Color, b: Color| {
            let (a, b) = (light(a), light(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        for scheme in Scheme::ALL {
            let palette = scheme.palette();
            // On a dark canvas every colour stands three to one against it. On a light one the
            // yellow cannot and stay yellow: it is held to what a part's label makes up for.
            let least = if palette.is_light() { 2.4 } else { 3.0 };
            for canvas in [palette.bg, palette.code_bg] {
                for (nth, colour) in palette.chart.iter().enumerate() {
                    assert!(colour[3] >= 1.0, "{scheme:?} {nth}: a part's colour is whole");
                    let stands = contrast(*colour, canvas);
                    assert!(stands >= least, "{scheme:?} colour {nth} stands {stands:.2} to one");
                }
            }
            for (nth, pair) in palette.chart.windows(2).enumerate() {
                let apart: f32 = (0..3).map(|c| (pair[0][c] - pair[1][c]).abs()).sum();
                assert!(apart > 0.3, "{scheme:?}: colours {nth} and {} are alike", nth + 1);
            }
        }
    }

    #[test]
    fn every_kind_an_agent_is_told_of_is_one_that_is_drawn() {
        let prompt = atroxabot_core::Agent::new("Scout").system_prompt(std::path::Path::new(""));
        let told = prompt.split_once("drawn as a diagram (").and_then(|(_, rest)| rest.split_once(')'));
        let kinds: Vec<&str> = told.map(|(kinds, _)| kinds.split(", ").collect()).unwrap_or_default();
        // The prompt names the kinds in plain words, which cost less than Mermaid's own: what
        // each word is the first word of, there.
        let words = [
            ("flowchart", "flowchart"),
            ("sequence", "sequenceDiagram"),
            ("state", "stateDiagram-v2"),
            ("class", "classDiagram"),
            ("ER", "erDiagram"),
            ("gantt", "gantt"),
            ("timeline", "timeline"),
            ("journey", "journey"),
            ("mindmap", "mindmap"),
            ("pie", "pie"),
            ("XY chart", "xychart-beta"),
            ("quadrant", "quadrantChart"),
            ("git graph", "gitGraph"),
        ];
        assert_eq!(kinds, words.map(|(told, _)| told), "the prompt names every kind");
        let mut known: Vec<&str> = words
            .iter()
            .filter_map(|(_, first)| atroxabot_diagram::Kind::named(first))
            .map(atroxabot_diagram::Kind::name)
            .collect();
        known.sort_unstable();
        known.dedup();
        assert_eq!(known.len(), 13, "each is a kind of its own: {kinds:?}");
        // And each is drawn: one of the crate's own diagrams of that kind comes to a picture.
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../diagram/samples");
        let mut drawn: Vec<&str> = std::fs::read_dir(folder)
            .expect("the samples")
            .flatten()
            .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
            .filter_map(|text| atroxabot_diagram::parse(&text))
            .filter(|diagram| !diagram.layout(&atroxabot_diagram::Roughly, 700.0).items.is_empty())
            .map(|diagram| diagram.kind.name())
            .collect();
        drawn.sort_unstable();
        drawn.dedup();
        assert_eq!(drawn, known, "a kind the prompt names draws nothing");
    }

    /// What the crate's own diagrams cost: to lay out with the app's fonts, to make ready for
    /// drawing, and to draw in a frame. Run with the other costs:
    /// `cargo test --release -p atroxabot costs -- --ignored --nocapture --test-threads=1`
    #[test]
    #[ignore = "a measurement; run by hand, in release"]
    fn costs_of_a_diagram() {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../diagram/samples");
        let mut files: Vec<_> =
            std::fs::read_dir(folder).expect("the samples").flatten().map(|entry| entry.path()).collect();
        files.retain(|path| path.extension().is_some_and(|kind| kind == "mmd"));
        files.sort();
        let fonts = Fonts::load();
        let palette = Scheme::Black.palette();
        let view = Rect::new(0.0, 0.0, 2400.0, 2400.0);
        let ms = |since: std::time::Instant| since.elapsed().as_secs_f64() * 1e3;
        println!("\n== diagrams: laid out and made ready once, drawn every frame they are in view");
        let mut texts: Vec<(String, String)> = files
            .iter()
            .map(|path| {
                let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                (name, std::fs::read_to_string(path).unwrap_or_default())
            })
            .collect();
        // The most a reply could ask for: far more than is ever in view.
        texts.push(("1990 dashed messages".to_owned(), dashed_messages()));
        for (name, text) in &texts {
            let Some(diagram) = atroxabot_diagram::parse(text) else { continue };
            // The first of each warms the font's caches, as an earlier reply would have.
            let _ = diagram.layout(&Measurer { fonts: &fonts, scale: 1.0 }, 760.0);
            let start = std::time::Instant::now();
            let scene = diagram.layout(&Measurer { fonts: &fonts, scale: 1.0 }, 760.0);
            let laid = ms(start);
            let start = std::time::Instant::now();
            let picture = Picture::new(&fonts, 1.0, &scene, 1.0);
            let made = ms(start);
            let (mut atlas, mut images, mut instances) = (GlyphAtlas::default(), ImageAtlas::default(), Vec::new());
            let (mut drawn, frames) = (0.0, 200);
            for _ in 0..frames {
                let mut p = Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, palette);
                let start = std::time::Instant::now();
                picture.draw(&mut p, (20.0, 20.0), palette.bg);
                drawn += ms(start);
            }
            println!(
                "  {name:<26} layout {laid:>7.3} ms, ready {made:>7.3} ms, a frame {:>6.3} ms | {:>5} quads of {} marks",
                drawn / f64::from(frames),
                instances.len(),
                picture.marks.len()
            );
        }
    }

    /// Room between the pictures of a sheet, the height of a picture's name, and of a sheet at most.
    const GAP: f32 = 24.0;
    const NAME: f32 = 22.0;
    const TALL: f32 = 1100.0;

    /// A picture on a sheet: which, and where.
    type Placed = (usize, f32, f32);

    /// Draws every diagram in the folder `ATROXABOT_DIAGRAMS` names (its `.mmd` files; the
    /// crate's own are in `crates/diagram/samples`) and saves them, for each theme, as sheets of
    /// several in the folder `ATROXABOT_SNAPSHOTS` names: to look at what a kind of diagram comes
    /// to, without opening the app. Says what each left out.
    /// `ATROXABOT_DIAGRAMS=<folder> ATROXABOT_SNAPSHOTS=<folder> cargo test -p atroxabot gallery -- --ignored --nocapture`
    /// `ATROXABOT_SNAPSHOT_SCALE=2` draws them at twice the pixels; `ATROXABOT_DIAGRAM_SHEET` is
    /// how wide a sheet is (1500).
    #[test]
    #[ignore = "draws on the GPU; run by hand to look at diagrams"]
    fn gallery() {
        let Some(dir) = std::env::var_os("ATROXABOT_DIAGRAMS").map(std::path::PathBuf::from) else { return };
        let Some(out) = std::env::var_os("ATROXABOT_SNAPSHOTS").map(std::path::PathBuf::from) else { return };
        let Some(mut gpu) = crate::gpu::Offscreen::new() else { return };
        let number = |name: &str| std::env::var(name).ok().and_then(|value| value.parse::<f32>().ok());
        let scale = number("ATROXABOT_SNAPSHOT_SCALE").filter(|scale| (1.0..=4.0).contains(scale)).unwrap_or(1.0);
        let sheet = number("ATROXABOT_DIAGRAM_SHEET").filter(|wide| (300.0..=4000.0).contains(wide)).unwrap_or(1500.0);
        std::fs::create_dir_all(&out).expect("the folder the sheets go in");
        let mut files: Vec<_> =
            std::fs::read_dir(&dir).expect("the folder of diagrams").flatten().map(|entry| entry.path()).collect();
        files.retain(|path| path.extension().is_some_and(|kind| kind == "mmd"));
        files.sort();
        let fonts = Fonts::load();
        let mut pictures = Vec::new();
        for path in &files {
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let text = std::fs::read_to_string(path).unwrap_or_default();
            let Some(diagram) = atroxabot_diagram::parse(&text) else {
                println!("{name}: no diagram");
                continue;
            };
            for problem in &diagram.problems {
                println!("{name}: line {}: {}", problem.line, problem.text);
            }
            let scene = diagram.layout(&Measurer { fonts: &fonts, scale }, 760.0);
            println!(
                "{name}: {} · {} x {} · {} items",
                diagram.kind.name(),
                scene.width,
                scene.height,
                scene.items.len()
            );
            pictures.push((name, Picture::new(&fonts, scale, &scene, 1.0)));
        }
        // Rows of pictures, each under its name, as many to a sheet as fit its width and its height.
        let mut sheets: Vec<(Vec<Placed>, f32)> = Vec::new();
        let (mut placed, mut x, mut y, mut row) = (Vec::new(), GAP, GAP, 0.0_f32);
        for (index, (_, picture)) in pictures.iter().enumerate() {
            if x > GAP && x + picture.size.0 + GAP > sheet {
                (x, y, row) = (GAP, y + row + GAP, 0.0);
            }
            if !placed.is_empty() && y + NAME + picture.size.1 + GAP > TALL {
                sheets.push((std::mem::take(&mut placed), y));
                (x, y, row) = (GAP, GAP, 0.0);
            }
            placed.push((index, x, y));
            x += picture.size.0.max(120.0) + GAP;
            row = row.max(NAME + picture.size.1);
        }
        if !placed.is_empty() {
            sheets.push((placed, y + row + GAP));
        }
        for scheme in Scheme::ALL {
            let palette = scheme.palette();
            for (page, (placed, tall)) in sheets.iter().enumerate() {
                let tall =
                    placed.iter().map(|&(index, _, y)| y + NAME + pictures[index].1.size.1 + GAP).fold(*tall, f32::max);
                let wide = placed.iter().map(|&(index, x, _)| x + pictures[index].1.size.0 + GAP).fold(sheet, f32::max);
                let (mut atlas, mut images, mut instances) = (GlyphAtlas::default(), ImageAtlas::default(), Vec::new());
                let view = Rect::new(0.0, 0.0, wide, tall);
                let mut p = Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, scale, view, palette);
                for &(index, x, y) in placed {
                    let (name, picture) = &pictures[index];
                    p.label(name, crate::theme::CAPTION, x, y, palette.text_faint);
                    let frame = Rect::new(x, y + NAME, picture.size.0, picture.size.1);
                    p.bordered(frame, palette.code_bg, crate::theme::RADIUS, 1.0, palette.border);
                    picture.draw(&mut p, (frame.x, frame.y), palette.code_bg);
                }
                let size = ((wide * scale).round() as u32, (tall * scale).round() as u32);
                let pixels = gpu.render(size, &instances, (&mut atlas.uploads, &mut images.uploads), scale, palette.bg);
                crate::shell::snapshot::write_png(
                    &out.join(format!("sheet-{}-{}.png", page + 1, scheme.key())),
                    size,
                    &pixels,
                );
            }
        }
    }

    #[test]
    fn a_rounded_outline_closes_on_itself() {
        let points = outline(Rect::new(10.0, 20.0, 100.0, 40.0), 8.0);
        assert_eq!((points.len(), points[0]), (4 * (CORNER + 1) + 1, points[points.len() - 1]));
        assert!(
            points.iter().all(|&(x, y)| (9.99..=110.01).contains(&x) && (19.99..=60.01).contains(&y)),
            "{points:?}"
        );
        // Square corners are four points, and a radius larger than the box is the box's half.
        assert_eq!(outline(Rect::new(0.0, 0.0, 10.0, 10.0), 0.0).len(), 5);
        assert!(
            outline(Rect::new(0.0, 0.0, 10.0, 10.0), 99.0)
                .iter()
                .all(|&(x, y)| (-0.01..=10.01).contains(&x) && (-0.01..=10.01).contains(&y))
        );
    }
}
