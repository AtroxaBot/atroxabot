//! Timelines (`timeline`): periods in order along a level line, each with the events that
//! happened in it stacked under it, gathered in sections.
//!
//! What is read: `title`, `section Name`, `period : event : event` (an event starts at a colon
//! with a blank after it, as in Mermaid, so `http://` stays whole), a line `: event` that adds
//! to the period before it, a period with no events, and `<br>` in any words. `direction` is
//! passed over: a timeline here always runs from left to right, wrapping onto more rows of the
//! line where its periods do not fit across at a readable width.

use crate::look;
use crate::rows::{column_width, fitting, rows};
use crate::scene::{Align, Font, Head, Measure, Point, Rect, Role, Scene, Stroke};
use crate::text;
use crate::{Chart, Source};

/// The most periods read: more are left out, and said.
const MOST: usize = 200;
/// The most events read of one period.
const EVENTS: usize = 50;
/// How wide a column is: at least (narrower wraps the line onto another row), and at most.
const COLUMN: (f32, f32) = (150.0, 220.0);
/// Between two columns.
const GAP: f32 = 16.0;
/// Room in an event's card around its words: across, and up and down.
const CARD_PAD: (f32, f32) = (12.0, 8.0);
/// Between two cards of a period.
const CARD_GAP: f32 = 8.0;
/// Between a period's name and the line, and between the line and the first card.
const LINE_GAP: (f32, f32) = (12.0, 16.0);
/// The radius of a period's dot on the line, and of the ring of canvas that parts it from it.
const DOT: (f32, f32) = (5.0, 8.0);
/// Between two rows of the line.
const ROW_GAP: f32 = 36.0;
/// How far the line runs past its first and last column.
const OVERHANG: f32 = 8.0;

/// A period and what happened in it.
#[derive(Debug, Clone, PartialEq)]
struct Period {
    name: String,
    events: Vec<String>,
    section: Option<usize>,
}

/// A timeline, read.
#[derive(Debug, Default)]
struct Timeline {
    sections: Vec<String>,
    periods: Vec<Period>,
}

/// Reads a timeline.
pub(crate) fn parse(source: &mut Source, title: &mut String) -> Box<dyn Chart> {
    Box::new(read(source, title))
}

/// Reads a timeline, as itself.
fn read(source: &mut Source, title: &mut String) -> Timeline {
    let mut chart = Timeline::default();
    let lines = std::mem::take(&mut source.lines);
    for line in &lines {
        if let Err(problem) = statement(line.text, &mut chart, title) {
            source.problem(line.number, problem);
        }
    }
    chart
}

/// One line of the timeline.
fn statement(line: &str, chart: &mut Timeline, title: &mut String) -> Result<(), String> {
    let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    match word {
        "title" => *title = text::label(rest),
        "section" => {
            if chart.sections.len() >= MOST {
                return Err(format!("only the first {MOST} sections are drawn"));
            }
            chart.sections.push(text::label(rest));
        }
        "direction" => {}
        _ => {
            let mut parts = pieces(line).into_iter();
            let name = text::label(parts.next().unwrap_or_default());
            let events: Vec<String> = parts.map(text::label).filter(|event| !event.is_empty()).collect();
            if name.is_empty() {
                // `: event`, which adds to the period before it.
                let period = chart.periods.last_mut().ok_or("an event needs a period before it")?;
                return add(period, events);
            }
            if chart.periods.len() >= MOST {
                return Err(format!("only the first {MOST} periods are drawn"));
            }
            let section = chart.sections.len().checked_sub(1);
            chart.periods.push(Period { name, events: Vec::new(), section });
            if let Some(period) = chart.periods.last_mut() {
                add(period, events)?;
            }
        }
    }
    Ok(())
}

/// A line cut at its colons. As in Mermaid an event starts at a colon with a blank after it, so
/// that one inside an event (`http://`, `16:9`) is part of it; the period's own colon may also
/// stand without a blank (`2004:Facebook`), unless it is a time of day (`09:30 : Standup`).
fn pieces(line: &str) -> Vec<&str> {
    let bytes = line.as_bytes();
    let mut out = Vec::new();
    let mut from = 0;
    for (at, byte) in bytes.iter().enumerate() {
        if *byte != b':' {
            continue;
        }
        let blank = bytes.get(at + 1).is_none_or(u8::is_ascii_whitespace);
        let timed = at > 0
            && bytes.get(at - 1).is_some_and(u8::is_ascii_digit)
            && bytes.get(at + 1).is_some_and(u8::is_ascii_digit);
        if blank || (out.is_empty() && !timed) {
            out.push(&line[from..at]);
            from = at + 1;
        }
    }
    out.push(&line[from..]);
    out
}

/// Adds `events` to `period`, as many as it may hold.
fn add(period: &mut Period, events: Vec<String>) -> Result<(), String> {
    let room = EVENTS.saturating_sub(period.events.len());
    let more = events.len() > room;
    period.events.extend(events.into_iter().take(room));
    if more { Err(format!("only the first {EVENTS} events of a period are drawn")) } else { Ok(()) }
}

/// The width an event's words are wrapped at in a column `column` wide.
fn wrap(column: f32) -> f32 {
    column - 2.0 * CARD_PAD.0
}

impl Chart for Timeline {
    fn layout(&self, measure: &dyn Measure, width: f32) -> Scene {
        let mut scene = Scene::default();
        if self.periods.is_empty() {
            return scene;
        }
        // The line runs a little past its columns, and ends in an arrowhead.
        let width = width - 3.0 * OVERHANG;
        let groups: Vec<Option<usize>> = self.periods.iter().map(|period| period.section).collect();
        let rows = rows(&groups, fitting(width, COLUMN.0, GAP));
        let across = rows.iter().map(ExactSizeIterator::len).max().unwrap_or(1);
        let column = column_width(width, across, GAP, COLUMN);
        let sectioned = self.periods.iter().any(|period| period.section.is_some());
        let x_of = |index: usize| (index as f32 * (column + GAP)).round();
        let mut top = 0.0_f32;
        let count = rows.len();
        for (row, range) in rows.into_iter().enumerate() {
            let periods = &self.periods[range];
            // The sections over this row's periods: a caption over a bracket.
            if sectioned {
                top += sections(&mut scene, measure, self, periods, (x_of, column), top);
            }
            // The periods' names stand on a common foot over the line.
            let names: Vec<f32> =
                periods.iter().map(|period| measure.text(&period.name, Font::STRONG, Some(column)).1).collect();
            let tallest = names.iter().copied().fold(0.0_f32, f32::max);
            let line_y = (top + tallest + LINE_GAP.0 + DOT.1).round() + 0.5;
            let last = x_of(periods.len() - 1) + column;
            let (from, to) = (Point::new(-OVERHANG, line_y), Point::new(last + OVERHANG, line_y));
            if row + 1 == count {
                scene.arrow(vec![from, Point::new(to.x + OVERHANG, line_y)], look::edge(), (Head::None, Head::Arrow));
            } else {
                scene.line(vec![from, to], look::edge());
            }
            let mut bottom = line_y;
            for (index, period) in periods.iter().enumerate() {
                let middle = x_of(index) + (column * 0.5).round();
                let foot = top + tallest;
                let at = Point::new(middle, foot);
                let name = period.name.as_str();
                scene.text_at(at, (Align::Middle, Align::End), name, Font::STRONG, Role::Ink, Some(column));
                // The cards first, then the stem that joins them to the dot behind them.
                let mut y = (line_y + DOT.1 + LINE_GAP.1).round();
                let mut cards = Scene::default();
                for event in &period.events {
                    let (_, tall) = measure.text(event, Font::LABEL, Some(wrap(column)));
                    let card = Rect::new(x_of(index) + 0.5, y + 0.5, column - 1.0, (tall + 2.0 * CARD_PAD.1).ceil());
                    cards.rect(card, look::RADIUS, Role::Node, look::outline());
                    let center = card.center();
                    let at = Point::new(center.x, center.y.round());
                    cards.text_at(
                        at,
                        (Align::Middle, Align::Middle),
                        event.as_str(),
                        Font::LABEL,
                        Role::Ink,
                        Some(wrap(column)),
                    );
                    y = (card.bottom() + CARD_GAP).round();
                }
                if !period.events.is_empty() {
                    let stem_end = y - CARD_GAP - 8.0;
                    scene.line(
                        vec![Point::new(middle + 0.5, line_y), Point::new(middle + 0.5, stem_end)],
                        look::guide(),
                    );
                    bottom = bottom.max(y - CARD_GAP);
                }
                scene.append(cards, 0.0, 0.0);
                let dot = Point::new(middle + 0.5, line_y);
                scene.rect(Rect::around(dot, (2.0 * DOT.1, 2.0 * DOT.1)), DOT.1, Role::Canvas, Stroke::NONE);
                // In sections, a period's dot says which it is of.
                let paint = period.section.map_or(Role::Solid, look::part);
                scene.rect(Rect::around(dot, (2.0 * DOT.0, 2.0 * DOT.0)), DOT.0, paint, Stroke::NONE);
            }
            top = (bottom + DOT.1 + ROW_GAP).round();
        }
        scene
    }
}

/// The captions of the sections over the periods of a row, each centred over a bracket that
/// spans its periods; a section that goes on from the row before is named again. Returns how
/// tall they are.
fn sections(
    scene: &mut Scene,
    measure: &dyn Measure,
    chart: &Timeline,
    periods: &[Period],
    (x_of, column): (impl Fn(usize) -> f32, f32),
    top: f32,
) -> f32 {
    // Each run of periods of one section: where it starts and ends, and its name.
    let mut runs = Vec::new();
    let mut start = 0;
    while start < periods.len() {
        let section = periods[start].section;
        let end =
            periods[start..].iter().position(|period| period.section != section).map_or(periods.len(), |n| start + n);
        if let Some(name) = section.and_then(|section| chart.sections.get(section)) {
            runs.push((x_of(start), x_of(end - 1) + column, name.as_str()));
        }
        start = end;
    }
    (look::sections(scene, measure, &runs, top) + 10.0 - top).ceil()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Item, Roughly};

    fn parsed(text: &str) -> (Timeline, String, Vec<crate::Problem>) {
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

    #[test]
    fn an_event_starts_at_a_colon_with_a_blank_after_it() {
        let (chart, _, problems) = parsed(
            "timeline\n 2005 : YouTube : see http://youtube.com : ratio 16:9\n 2006:Twitter\n 09:30 : Standup\n : at 10:00\n with: colon",
        );
        assert_eq!(problems, []);
        let read: Vec<(&str, Vec<&str>)> =
            chart.periods.iter().map(|p| (p.name.as_str(), p.events.iter().map(String::as_str).collect())).collect();
        assert_eq!(
            read,
            [
                ("2005", vec!["YouTube", "see http://youtube.com", "ratio 16:9"]),
                ("2006", vec!["Twitter"]),
                ("09:30", vec!["Standup", "at 10:00"]),
                ("with", vec!["colon"]),
            ]
        );
    }

    #[test]
    fn every_statement_is_read() {
        let (chart, title, problems) = parsed(
            "timeline\n title History of the API\n direction LR\n 2019 : First commit\n section Growth\n \
             2020 : Public beta : <b>Webhooks</b>\n      : Rate limits\n 2021\n section Scale\n \
             2022 : Regions<br>EU and US : SDKs\n 09:30 : Standup: Review",
        );
        assert_eq!(problems, []);
        assert_eq!(title, "History of the API");
        assert_eq!(chart.sections, ["Growth", "Scale"]);
        let periods: Vec<(&str, Vec<&str>, Option<usize>)> = chart
            .periods
            .iter()
            .map(|period| (period.name.as_str(), period.events.iter().map(String::as_str).collect(), period.section))
            .collect();
        assert_eq!(
            periods,
            [
                ("2019", vec!["First commit"], None),
                ("2020", vec!["Public beta", "Webhooks", "Rate limits"], Some(0)),
                ("2021", vec![], Some(0)),
                ("2022", vec!["Regions\nEU and US", "SDKs"], Some(1)),
                ("09:30", vec!["Standup", "Review"], Some(1)),
            ]
        );
    }

    #[test]
    fn what_makes_no_sense_is_said_and_the_rest_drawn() {
        let (chart, _, problems) = parsed("timeline\n : orphan event\n 2020 : a\n");
        assert_eq!(problems.iter().map(|problem| problem.line).collect::<Vec<_>>(), [2]);
        assert_eq!(chart.periods.len(), 1);
        let many_events = format!("timeline\n 2020 {}", " : e".repeat(80));
        let (chart, _, problems) = parsed(&many_events);
        assert_eq!((chart.periods[0].events.len(), problems.len()), (EVENTS, 1));
        for odd in ["", ":", "::::", " : ", "section", "title", "\u{202e}é : \u{0}", "a : b : c : d"] {
            let (chart, _, _) = parsed(&format!("timeline\n{odd}\n{odd}"));
            for width in [f32::NAN, -5.0, 0.0, 300.0, 1e9] {
                let scene = chart.layout(&Roughly, width);
                if let Some(bounds) = scene.bounds(&Roughly) {
                    assert!(bounds.w.is_finite() && bounds.h.is_finite() && bounds.w < 2000.0, "{odd:?}");
                }
            }
        }
        let many = (0..5000).fold(String::from("timeline\n"), |text, n| text + &format!("section S{n}\n {n} : e{n}\n"));
        let chart = crate::parse(&many).unwrap();
        assert!(!chart.problems.is_empty());
        let scene = chart.layout(&Roughly, 720.0);
        assert!(scene.height.is_finite() && scene.width <= 760.0);
        assert_eq!(crate::parse("timeline").unwrap().layout(&Roughly, 720.0).items.len(), 0);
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
    fn nothing_overlaps_and_everything_is_inside() {
        for text in [
            include_str!("../samples/timeline-1-product.mmd"),
            include_str!("../samples/timeline-2-sections.mmd"),
            include_str!("../samples/timeline-3-tiny.mmd"),
            include_str!("../samples/timeline-4-long.mmd"),
        ] {
            let chart = crate::parse(text).unwrap();
            assert_eq!(chart.problems, [], "{text}");
            for width in [360.0, 760.0, 1300.0] {
                let scene = chart.layout(&Roughly, width);
                let all = Rect::new(0.0, 0.0, scene.width, scene.height);
                assert!(all.holds(scene.bounds(&Roughly).unwrap(), 0.01));
                let bounds = scene.bounds(&Roughly).unwrap();
                assert!(scene.width <= width.max(COLUMN.0 + 80.0) + 1.0, "{} at {width}: {bounds:?}", scene.width);
                let found = words(&scene);
                for (index, (text, rect)) in found.iter().enumerate() {
                    for (other, there) in &found[index + 1..] {
                        assert!(!rect.overlaps(*there), "{text} overlaps {other}");
                    }
                }
            }
        }
    }
}
