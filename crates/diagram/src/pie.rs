//! Pie charts (`pie`): the parts of a whole, drawn as a ring with the largest part first,
//! clockwise from the top, and a legend beside it that says what each part is and how much of
//! the whole it makes.
//!
//! What is read: `pie`, `pie showData`, `pie title Words` (and both), a `title` line, a
//! `showData` line, and rows `"Label" : 42.5`. A value that is zero, below zero or no number is
//! left out and said. More parts than [`SHOWN`] are drawn as the largest ones and one "Other"
//! that gathers the rest in grey, so that every part keeps a colour of its own.

use crate::scene::{Align, Font, Measure, Point, Rect, Role, Scene, Stroke};
use crate::text;
use crate::{Chart, Source};

/// The most rows read: a larger pie is cut off, and says so.
const MOST: usize = 400;
/// The most parts drawn, "Other" included: as many as a theme has colours for parts.
const SHOWN: usize = 8;
/// To the ring's outer edge, and to its inner one.
const RING: (f32, f32) = (96.0, 60.0);
/// The line of the canvas between two parts.
const HAIRLINE: f32 = 2.0;
/// Between the ring and its legend.
const BESIDE: f32 = 40.0;
/// The swatch before a part's label: its size, and the room after it.
const SWATCH: (f32, f32) = (10.0, 10.0);
/// Between two columns of the legend.
const COLUMN_GAP: f32 = 20.0;
/// Between two rows of the legend.
const ROW_GAP: f32 = 8.0;
/// The width a label in the legend is wrapped at.
const LABEL_WRAP: f32 = 240.0;

/// A part of the whole.
#[derive(Debug, Clone, PartialEq)]
struct Slice {
    label: String,
    value: f64,
}

/// A pie chart, read.
#[derive(Debug, Default)]
struct Pie {
    /// Its parts, the largest first.
    slices: Vec<Slice>,
    /// Each part's value is shown beside its share.
    show_data: bool,
}

/// Reads a pie chart.
pub(crate) fn parse(source: &mut Source, title: &mut String) -> Box<dyn Chart> {
    Box::new(read(source, title))
}

/// Reads a pie chart, as itself.
fn read(source: &mut Source, title: &mut String) -> Pie {
    let mut pie = Pie::default();
    header(source.header, &mut pie, title);
    let lines = std::mem::take(&mut source.lines);
    for line in &lines {
        if pie.slices.len() >= MOST {
            source.problem(line.number, format!("only the first {MOST} parts are drawn"));
            break;
        }
        if let Err(problem) = row(line.text, &mut pie, title) {
            source.problem(line.number, problem);
        }
    }
    // The largest first; of two alike, the one written first.
    pie.slices.sort_by(|a, b| b.value.total_cmp(&a.value));
    pie
}

/// What stands after `pie`: `showData`, then perhaps `title` and the title.
fn header(header: &str, pie: &mut Pie, title: &mut String) {
    let mut rest = header.trim();
    if let Some(after) = rest.strip_prefix("showData") {
        pie.show_data = true;
        rest = after.trim_start();
    }
    if let Some(after) = rest.strip_prefix("title") {
        *title = text::label(after);
    }
}

/// One line of the chart: a part, a title or `showData`.
fn row(line: &str, pie: &mut Pie, title: &mut String) -> Result<(), String> {
    if line == "showData" {
        pie.show_data = true;
        return Ok(());
    }
    if let Some(after) = line.strip_prefix("title").filter(|after| after.is_empty() || after.starts_with(' ')) {
        *title = text::label(after);
        return Ok(());
    }
    // The label is quoted, and may hold a colon; the value stands after the colon that follows it.
    let (label, value) = match line.strip_prefix('"').and_then(|inner| inner.split_once('"')) {
        Some((label, after)) => {
            (label, after.trim_start().strip_prefix(':').ok_or("a part needs a colon before its value")?)
        }
        None => line.rsplit_once(':').ok_or_else(|| format!("did not understand \"{}\"", text::clip(line)))?,
    };
    let label = text::label(label);
    let value = value.trim();
    let number = value.parse::<f64>().ok().filter(|number| number.is_finite() && number.abs() < 1e300);
    match number {
        None => Err(format!("{} is no number", text::clip(value))),
        Some(number) if number <= 0.0 => {
            Err(format!("{} is left out: its value is not above zero", text::clip(&label)))
        }
        Some(number) => {
            pie.slices.push(Slice { label, value: number });
            Ok(())
        }
    }
}

/// A number as it is read best: whole without a point, else with at most two places.
fn number(value: f64) -> String {
    if (value - value.round()).abs() < 1e-9 && value.abs() < 1e15 {
        format!("{value:.0}")
    } else if value.abs() >= 1e15 {
        format!("{value:.2e}")
    } else {
        let text = format!("{value:.2}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

/// Each share as a percentage, all with the same number of places: none where none needs one.
fn percentages(shares: &[f64]) -> Vec<String> {
    let places = usize::from(shares.iter().any(|share| (share * 1000.0).round() % 10.0 != 0.0));
    shares.iter().map(|share| format!("{:.*}%", places, share * 100.0)).collect()
}

impl Pie {
    /// The parts that are drawn: the largest, and one that gathers the rest when there are too many.
    fn shown(&self) -> Vec<Slice> {
        if self.slices.len() <= SHOWN {
            return self.slices.clone();
        }
        let mut shown = self.slices[..SHOWN - 1].to_vec();
        let rest = self.slices[SHOWN - 1..].iter().map(|slice| slice.value).sum();
        shown.push(Slice { label: "Other".to_owned(), value: rest });
        shown
    }
}

impl Chart for Pie {
    fn layout(&self, measure: &dyn Measure, _: f32) -> Scene {
        let slices = self.shown();
        let total: f64 = slices.iter().map(|slice| slice.value).sum();
        let mut scene = Scene::default();
        if slices.is_empty() || !total.is_finite() || total <= 0.0 {
            return scene;
        }
        let shares: Vec<f64> = slices.iter().map(|slice| slice.value / total).collect();
        // What gathers the rest is no part of its own: it is drawn in grey.
        let gathered = (self.slices.len() > SHOWN).then_some(SHOWN - 1);
        let colour = |part: usize| Role::Part(if gathered == Some(part) { u8::MAX } else { part as u8 });
        let center = Point::new(RING.0, RING.0);

        // The ring: each part a sector, a hairline of the canvas where two meet.
        let mut start = 0.0_f32;
        for (part, share) in shares.iter().enumerate() {
            let sweep = *share as f32;
            scene.sector(center, RING, (start, sweep), colour(part));
            start += sweep;
        }
        if slices.len() > 1 {
            let mut at = 0.0_f32;
            for share in &shares {
                let angle = at * std::f32::consts::TAU;
                let (dx, dy) = (angle.sin(), -angle.cos());
                let point = |reach: f32| Point::new(center.x + dx * reach, center.y + dy * reach);
                scene.line(vec![point(RING.1 - 1.0), point(RING.0 + 1.0)], Stroke::new(Role::Canvas, HAIRLINE));
                at += *share as f32;
            }
        }

        // The legend: a swatch, the label, then the numbers, each column right-aligned.
        let labels: Vec<(f32, f32)> =
            slices.iter().map(|slice| measure.text(&slice.label, Font::LABEL, Some(LABEL_WRAP))).collect();
        let values: Vec<String> = slices.iter().map(|slice| number(slice.value)).collect();
        let percents = percentages(&shares);
        let widest = |texts: &[String]| {
            texts.iter().map(|text| measure.text(text, Font::LABEL, None).0).fold(0.0_f32, f32::max).ceil()
        };
        let label_w = labels.iter().map(|size| size.0).fold(0.0_f32, f32::max).ceil();
        let line = measure.text("0", Font::LABEL, None).1;
        let rows: Vec<f32> = labels.iter().map(|size| size.1.max(line).ceil()).collect();
        let tall = rows.iter().sum::<f32>() + ROW_GAP * (rows.len() - 1) as f32;
        let left = (2.0 * RING.0 + BESIDE).round();
        let label_x = left + SWATCH.0 + SWATCH.1;
        let value_end = label_x + label_w + COLUMN_GAP + if self.show_data { widest(&values) } else { 0.0 };
        let percent_end = value_end + if self.show_data { COLUMN_GAP } else { 0.0 } + widest(&percents);
        let mut y = (center.y - tall * 0.5).round();
        for (part, (((slice, row), value), percent)) in slices.iter().zip(&rows).zip(&values).zip(&percents).enumerate()
        {
            // The swatch stands by the label's first line.
            let first = (y + line * 0.5).round();
            let swatch = Rect::new(left, first - SWATCH.0 * 0.5, SWATCH.0, SWATCH.0);
            scene.rect(swatch, 3.0, colour(part), Stroke::NONE);
            let at = Point::new(label_x, y);
            scene.text_at(at, (Align::Start, Align::Start), &slice.label, Font::LABEL, Role::Ink, Some(LABEL_WRAP));
            if self.show_data {
                let at = Point::new(value_end, y);
                scene.text_at(at, (Align::End, Align::Start), value, Font::LABEL, Role::Faint, None);
            }
            let at = Point::new(percent_end, y);
            scene.text_at(at, (Align::End, Align::Start), percent, Font::LABEL, Role::Muted, None);
            y += row + ROW_GAP;
        }
        scene
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Item, Roughly};

    fn parsed(text: &str) -> (Pie, String, Vec<crate::Problem>) {
        let lines: Vec<crate::Line> = text
            .lines()
            .enumerate()
            .skip(1)
            .filter(|(_, line)| !line.trim().is_empty())
            .map(|(index, line)| crate::Line { number: index + 1, indent: 0, text: line.trim() })
            .collect();
        let header = text.lines().next().unwrap_or_default().split_once(' ').map_or("", |(_, rest)| rest);
        let mut source = Source { header, lines, problems: Vec::new() };
        let mut title = String::new();
        let pie = read(&mut source, &mut title);
        (pie, title, source.problems)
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
    fn the_header_rows_and_title_are_read() {
        let (pie, title, problems) =
            parsed("pie showData title Pets adopted\n \"Dogs\" : 386\n \"Cats: the best\" :  85.5\n Rats : 15");
        assert_eq!(problems, []);
        assert!(pie.show_data);
        assert_eq!(title, "Pets adopted");
        let read: Vec<(&str, f64)> = pie.slices.iter().map(|slice| (slice.label.as_str(), slice.value)).collect();
        assert_eq!(read, [("Dogs", 386.0), ("Cats: the best", 85.5), ("Rats", 15.0)]);
        let (pie, title, problems) = parsed("pie\n title Key elements\n showData\n \"Iron\" : 5\n \"Gold\" : 42.96");
        assert_eq!((problems, title.as_str(), pie.show_data), (Vec::new(), "Key elements", true));
        assert_eq!(pie.slices[0].label, "Gold", "the largest first");
        let (_, title, _) = parsed("pie title Only a title");
        assert_eq!(title, "Only a title");
    }

    #[test]
    fn what_is_no_part_is_said_and_left_out() {
        let (pie, _, problems) = parsed(
            "pie\n \"Zero\" : 0\n \"Less\" : -3\n \"Word\" : many\n \"Huge\" : 1e999\n no colon here\n \"Ok\" : 2",
        );
        assert_eq!(problems.iter().map(|problem| problem.line).collect::<Vec<_>>(), [2, 3, 4, 5, 6]);
        assert_eq!(pie.slices.len(), 1);
        // Hostile: nothing, garbage, a great many parts, odd unicode, numbers at the edge.
        for odd in [
            "",
            "\"",
            ":",
            "\"a\"",
            "\" : 1",
            "é:ü",
            "\"\u{202e}x\" : 1e30",
            "title",
            "showData showData",
            "\"n\" : NaN",
        ] {
            let (pie, _, _) = parsed(&format!("pie\n {odd}\n \"tiny\" : 1e-300"));
            let scene = pie.layout(&Roughly, 600.0);
            let bounds = scene.bounds(&Roughly).unwrap();
            assert!(bounds.w.is_finite() && bounds.h.is_finite(), "{odd}");
        }
        let many = (1..5000).fold(String::from("pie\n"), |text, n| text + &format!("\"p{n}\" : {n}\n"));
        let chart = crate::parse(&many).unwrap();
        assert!(!chart.problems.is_empty());
        let scene = chart.layout(&Roughly, 720.0);
        assert!(scene.width.is_finite() && scene.height.is_finite() && scene.width > 100.0);
        assert_eq!(crate::parse("pie").unwrap().layout(&Roughly, 720.0).items.len(), 0);
    }

    #[test]
    fn many_parts_are_gathered_as_other_and_shares_add_up() {
        let text = (1..=14).fold(String::from("pie\n"), |text, n| text + &format!("\"p{n}\" : {n}\n"));
        let (pie, _, problems) = parsed(&text);
        assert_eq!(problems, []);
        let shown = pie.shown();
        assert_eq!(shown.len(), SHOWN);
        assert_eq!((shown[0].label.as_str(), shown[SHOWN - 1].label.as_str()), ("p14", "Other"));
        assert!((shown[SHOWN - 1].value - f64::from((1..=7).sum::<i32>())).abs() < 1e-9);
        let scene = pie.layout(&Roughly, 600.0);
        let sweeps: f32 = scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Sector { sweep, .. } => Some(*sweep),
                _ => None,
            })
            .sum();
        assert!((sweeps - 1.0).abs() < 1e-4, "{sweeps}");
        assert!(texts(&scene).contains(&"Other"));
    }

    #[test]
    fn numbers_and_percentages_read_alike() {
        assert_eq!([number(386.0), number(42.96), number(0.5), number(1.0 / 3.0)], ["386", "42.96", "0.5", "0.33"]);
        assert_eq!(percentages(&[0.5, 0.25, 0.25]), ["50%", "25%", "25%"]);
        assert_eq!(percentages(&[0.875, 0.125]), ["87.5%", "12.5%"], "one place for all where one needs it");
    }

    #[test]
    fn the_legend_stands_beside_the_ring_and_its_numbers_line_up() {
        let chart = crate::parse("pie showData\n \"Rust\" : 60\n \"TypeScript\" : 30\n \"Shell\" : 10").unwrap();
        let scene = chart.layout(&Roughly, 720.0);
        let all = Rect::new(0.0, 0.0, scene.width, scene.height);
        assert!(all.holds(scene.bounds(&Roughly).unwrap(), 0.01));
        // The percentages end at one place, and so do the values.
        let ends = |wanted: &[&str]| -> Vec<f32> {
            scene
                .items
                .iter()
                .filter_map(|item| match item {
                    Item::Text { text, at, align: (Align::End, _), .. } if wanted.contains(&text.as_str()) => {
                        Some(at.x)
                    }
                    _ => None,
                })
                .collect()
        };
        let percents = ends(&["60%", "30%", "10%"]);
        let values = ends(&["60", "30", "10"]);
        assert_eq!((percents.len(), values.len()), (3, 3));
        assert!(
            percents.windows(2).all(|pair| (pair[0] - pair[1]).abs() < 0.01)
                && values.windows(2).all(|pair| (pair[0] - pair[1]).abs() < 0.01)
        );
        assert!(values[0] < percents[0]);
        // A single part is a whole ring, with no hairline.
        let one = crate::parse("pie\n \"All\" : 1").unwrap().layout(&Roughly, 720.0);
        assert!(!one.items.iter().any(|item| matches!(item, Item::Line { .. })));
        assert!(one.items.iter().any(
            |item| matches!(item, Item::Sector { sweep, inner, .. } if (*sweep - 1.0).abs() < 1e-6 && *inner > 0.0)
        ));
    }

    #[test]
    fn the_samples_read_without_a_problem() {
        for text in [
            include_str!("../samples/pie-1-languages.mmd"),
            include_str!("../samples/pie-2-showdata.mmd"),
            include_str!("../samples/pie-3-many.mmd"),
            include_str!("../samples/pie-4-one.mmd"),
            include_str!("../samples/pie-5-budget.mmd"),
        ] {
            let chart = crate::parse(text).unwrap();
            assert_eq!(chart.problems, [], "{text}");
            let scene = chart.layout(&Roughly, 760.0);
            let all = Rect::new(0.0, 0.0, scene.width, scene.height);
            assert!(all.holds(scene.bounds(&Roughly).unwrap(), 0.01));
        }
    }
}
