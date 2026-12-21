//! XY charts (`xychart-beta`): bars and lines over a row of categories and an axis of numbers,
//! upright or, with `horizontal`, turned a quarter so that the bars lie level.
//!
//! What is read: `horizontal` (after the kind, or on a line of its own); `title`; `x-axis` with
//! an optional name and either categories (`[a, b, "c d"]`) or a range (`0 --> 100`, spread over
//! as many places as the longest series has values); `y-axis` with an optional name and an
//! optional range (without one it runs from the data's least to its most, rounded to a pleasant
//! number, from 0 unless a value is below it); and any number of `bar [..]` and `line [..]`
//! series, each optionally named (`bar "Revenue" [1, 2, 3]`), which puts it in a legend; a
//! value may carry words (`25 "Launch"`), drawn by its point on a line and passed over on a bar.

use crate::look;
use crate::scene::{Align, Font, Item, Measure, Paint, Point, Rect, Role, Scene, Stroke};
use crate::text;
use crate::{Chart, Source};

/// The most series drawn.
const MOST_SERIES: usize = 12;
/// The most categories, and values of a series, drawn.
const MOST_VALUES: usize = 200;
/// The largest number drawn as itself: what is beyond it is drawn as this.
const LIMIT: f64 = 1e15;
/// The widest a chart grows, however much room there is.
const WIDEST: f32 = 760.0;
/// How tall the plot of an upright chart is.
const PLOT_TALL: f32 = 288.0;
/// The widest a category of an upright chart is: a chart of few is narrower, not emptier.
const BAND: f32 = 104.0;
/// The narrowest a plot is.
const NARROWEST: f32 = 240.0;
/// The widest an upright bar is.
const WIDEST_BAR: f32 = 56.0;
/// Between the numbers of an axis and the plot.
const TICK_GAP: f32 = 8.0;
/// Between the plot and the categories' names.
const NAME_GAP: f32 = 8.0;
/// Between a name of the axes and what it names.
const CAPTION_GAP: f32 = 12.0;
/// Between the row over the plot (an axis's name, the legend) and the plot.
const HEAD_GAP: f32 = 18.0;
/// How round a bar's free end is.
const BAR_RADIUS: f32 = 3.0;
/// Between bars of one category.
const BAR_GAP: f32 = 3.0;
/// How thick a level bar is when it is the only one of its category, and when it is not.
const BAR_THICK: (f32, f32) = (20.0, 14.0);
/// How wide a line is.
const LINE_WIDTH: f32 = 2.0;
/// The widest a category's name stands beside a level chart before it is wrapped.
const SIDE_WRAP: f32 = 168.0;
/// Values are written at the bars' ends when there are no more bars than this.
const WRITTEN: usize = 8;
/// How wide a legend's swatch is, and the gap after it.
const SWATCH: (f32, f32) = (16.0, 6.0);
/// Between two entries of a legend.
const ENTRY_GAP: f32 = 18.0;
/// Between two rows of a legend.
const ROW_GAP: f32 = 6.0;

/// How a series is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    Bar,
    Line,
}

/// A series of values, one for each category; `None` where a value was not a number.
#[derive(Debug, Clone, PartialEq)]
struct Series {
    mark: Mark,
    name: String,
    values: Vec<Option<f64>>,
    /// The words each value carries (`25 "Launch"`), empty for none: a line's are drawn by its points.
    labels: Vec<String>,
}

/// What the axis across says.
#[derive(Debug, Clone, PartialEq, Default)]
enum Across {
    /// Nothing: the categories are numbered.
    #[default]
    Unsaid,
    /// The categories, by name.
    Named(Vec<String>),
    /// A range of numbers, spread evenly over the values.
    Range(f64, f64),
}

/// An XY chart, read.
#[derive(Debug, Default)]
struct XyChart {
    /// Whether the bars lie level, the categories down the left.
    horizontal: bool,
    /// The name of the axis of categories.
    x_name: String,
    across: Across,
    /// The name of the axis of numbers.
    y_name: String,
    /// The range of the axis of numbers, if the text gives one.
    y_range: Option<(f64, f64)>,
    series: Vec<Series>,
}

/// Reads an XY chart.
pub(crate) fn parse(source: &mut Source, title: &mut String) -> Box<dyn Chart> {
    Box::new(read(source, title))
}

/// Reads an XY chart, as itself.
fn read(source: &mut Source, title: &mut String) -> XyChart {
    let mut chart = XyChart::default();
    for word in source.header.split_whitespace() {
        match word {
            "horizontal" => chart.horizontal = true,
            "vertical" => chart.horizontal = false,
            _ => source.problem(1, format!("{} is no way to lay a chart", text::clip(word))),
        }
    }
    let lines = std::mem::take(&mut source.lines);
    for line in &lines {
        let mut said = Vec::new();
        if let Err(problem) = statement(line.text, &mut chart, title, &mut said) {
            source.problem(line.number, problem);
        }
        for problem in said {
            source.problem(line.number, problem);
        }
    }
    chart
}

/// One line of the chart. What it could not read of an otherwise good line goes in `said`.
fn statement(line: &str, chart: &mut XyChart, title: &mut String, said: &mut Vec<String>) -> Result<(), String> {
    let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let rest = rest.trim();
    match word {
        "title" => *title = text::label(rest),
        "horizontal" if rest.is_empty() => chart.horizontal = true,
        "vertical" if rest.is_empty() => chart.horizontal = false,
        "x-axis" => {
            let (name, across) = axis(rest, true)?;
            chart.x_name = name;
            match across {
                Some(Across::Named(mut names)) => {
                    if names.len() > MOST_VALUES {
                        said.push(format!("only the first {MOST_VALUES} categories are drawn"));
                        names.truncate(MOST_VALUES);
                    }
                    chart.across = Across::Named(names);
                }
                Some(other) => chart.across = other,
                None => {}
            }
        }
        "y-axis" => {
            let (name, range) = axis(rest, false)?;
            chart.y_name = name;
            if let Some(Across::Range(low, high)) = range {
                chart.y_range = Some((low, high));
            }
        }
        "bar" | "line" => {
            if chart.series.len() >= MOST_SERIES {
                return Err(format!("only the first {MOST_SERIES} series are drawn"));
            }
            let mark = if word == "bar" { Mark::Bar } else { Mark::Line };
            let (name, inside) = bracketed(rest).ok_or("a series needs its values in brackets")?;
            let items = items(inside);
            if items.len() > MOST_VALUES {
                said.push(format!("only the first {MOST_VALUES} values of a series are drawn"));
            }
            let (values, labels) = items
                .iter()
                .take(MOST_VALUES)
                .map(|item| {
                    // `540 "PaLM"`: a value, then words in quotes.
                    let (value, label) = match item.find('"') {
                        Some(at) if at > 0 => (&item[..at], text::label(&item[at..])),
                        _ => (*item, String::new()),
                    };
                    (number(value, said), label)
                })
                .unzip();
            chart.series.push(Series { mark, name: text::label(name), values, labels });
        }
        _ => return Err(format!("did not understand \"{}\"", text::clip(line))),
    }
    Ok(())
}

/// `name [inside]`: what stands before the brackets and what stands in them. `None` when there
/// are no brackets, they are never closed, or something follows them.
fn bracketed(text: &str) -> Option<(&str, &str)> {
    // A bracket inside a quoted name is part of the name.
    let mut quoted = false;
    let open = text.char_indices().find_map(|(at, c)| {
        if c == '"' {
            quoted = !quoted;
        }
        (c == '[' && !quoted).then_some(at)
    })?;
    let close = text.rfind(']').filter(|close| *close > open)?;
    text[close + 1..].trim().is_empty().then(|| (&text[..open], &text[open + 1..close]))
}

/// An axis: its name, then perhaps categories in brackets (if `named` ones may stand there) or
/// a range `low --> high`.
fn axis(rest: &str, named: bool) -> Result<(String, Option<Across>), String> {
    if rest.contains('[') {
        if !named {
            return Err("only the axis across has categories".to_owned());
        }
        let (name, inside) = bracketed(rest).ok_or("the categories are never closed")?;
        let categories = items(inside).iter().map(|item| text::label(item)).collect();
        return Ok((text::label(name), Some(Across::Named(categories))));
    }
    let Some((left, right)) = rest.split_once("-->") else { return Ok((text::label(rest), None)) };
    // The low end is the last word before the arrow; what stands before it is the name.
    let left = left.trim_end();
    let (name, low) = match left.rfind(char::is_whitespace) {
        Some(at) => (&left[..at], &left[at..]),
        None => ("", left),
    };
    let end = |word: &str| {
        word.trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .map(|value| value.clamp(-LIMIT, LIMIT))
            .ok_or_else(|| format!("{} is no number", text::clip(word.trim())))
    };
    let (mut low, mut high) = (end(low)?, end(right)?);
    if low > high {
        std::mem::swap(&mut low, &mut high);
    }
    if high - low <= f64::EPSILON * 64.0 * high.abs().max(low.abs()).max(1e-300) {
        return Err("a range needs two different ends".to_owned());
    }
    Ok((text::label(name), Some(Across::Range(low, high))))
}

/// The items of a list, parted by commas outside quotes.
fn items(list: &str) -> Vec<&str> {
    let (mut parts, mut start, mut quoted) = (Vec::new(), 0, false);
    for (at, c) in list.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => {
                parts.push(list[start..at].trim());
                start = at + 1;
            }
            _ => {}
        }
    }
    parts.push(list[start..].trim());
    if parts.len() == 1 && parts[0].is_empty() {
        parts.clear();
    }
    parts
}

/// A value of a series: a finite number, kept within [`LIMIT`]. What is none is said, and missing.
fn number(item: &str, said: &mut Vec<String>) -> Option<f64> {
    let value = item.trim().trim_matches('"').parse::<f64>().ok().filter(|value| value.is_finite());
    match value {
        None => {
            said.push(format!("{} is no number", text::clip(item)));
            None
        }
        Some(value) if value.abs() > LIMIT => {
            said.push(format!("{} is too large to draw", text::clip(item)));
            Some(value.clamp(-LIMIT, LIMIT))
        }
        Some(value) => Some(value),
    }
}

/// The axis of numbers: where it starts and ends, and the numbers marked on it.
#[derive(Debug, Clone, PartialEq)]
struct Scale {
    low: f64,
    high: f64,
    step: f64,
    ticks: Vec<f64>,
}

/// The pleasant steps between marks, as multiples of a power of ten.
const STEPS: [f64; 4] = [1.0, 2.0, 2.5, 5.0];

impl Scale {
    /// A scale that holds `least` to `most`, from 0 unless a value is below it, ending on marks.
    fn holding(least: f64, most: f64) -> Self {
        let (low, mut high) = (least.min(0.0), most.max(0.0));
        if high - low <= f64::MIN_POSITIVE * 1e10 {
            high = low + 1.0;
        }
        let span = high - low;
        // The tightest range that ends on marks, then the count of marks nearest five.
        let mut best: Option<(f64, f64, usize)> = None;
        for step in candidates(span) {
            let (from, to) = ((low / step).floor() * step, (high / step).ceil() * step);
            let count = ((to - from) / step).round() as usize + 1;
            if !(4..=7).contains(&count) {
                continue;
            }
            let better = best.is_none_or(|(_, best_step, marks)| {
                let size = best_step * (marks - 1) as f64;
                to - from < size - span * 1e-9
                    || ((to - from - size).abs() <= span * 1e-9 && count.abs_diff(5) < marks.abs_diff(5))
            });
            if better {
                best = Some((from, step, count));
            }
        }
        let Some((from, step, count)) = best else { return Self::within(low, high) };
        let to = from + step * (count - 1) as f64;
        Self { low: from, high: to, step, ticks: marks(from, to, step) }
    }

    /// A scale from `low` to `high` as the text gives them, marked where pleasant numbers fall.
    fn within(low: f64, high: f64) -> Self {
        let span = high - low;
        // Marks at both ends first, so that the plot is closed at its top; then the count
        // nearest five.
        let mut best: Option<(f64, (bool, usize))> = None;
        for step in candidates(span) {
            let found = marks(low, high, step);
            let count = found.len();
            let ends = |end: f64| found.iter().any(|mark| (mark - end).abs() <= span * 1e-9);
            let score = (!(ends(low) && ends(high)), count.abs_diff(5));
            if (3..=7).contains(&count) && best.is_none_or(|(_, best)| score < best) {
                best = Some((step, score));
            }
        }
        let step = best.map_or(span / 4.0, |(step, _)| step);
        Self { low, high, step, ticks: marks(low, high, step) }
    }

    /// How far along the axis `value` lies, from 0 at its low end to 1 at its high one.
    fn along(&self, value: f64) -> f32 {
        let span = self.high - self.low;
        if span > 0.0 { ((value - self.low) / span).clamp(0.0, 1.0) as f32 } else { 0.0 }
    }
}

/// The steps worth trying for a span: pleasant ones around a fifth of it.
fn candidates(span: f64) -> Vec<f64> {
    if !(span.is_finite() && span > 0.0) {
        return Vec::new();
    }
    let power = span.log10().floor();
    let mut steps = Vec::with_capacity(12);
    for shift in [-2.0, -1.0, 0.0] {
        for step in STEPS {
            steps.push(step * 10_f64.powf(power + shift));
        }
    }
    steps.retain(|step| step.is_finite() && *step > 0.0);
    steps
}

/// The multiples of `step` from `low` to `high`; never more than twelve, and the two ends when
/// the step makes no sense.
fn marks(low: f64, high: f64, step: f64) -> Vec<f64> {
    let many = (high - low) / step;
    if !(step > 0.0 && many.is_finite() && many <= 11.5) {
        return vec![low, high];
    }
    let first = (low / step - 1e-9).ceil();
    let last = (high / step + 1e-9).floor();
    if !(first.is_finite() && last.is_finite()) || first.abs() > 1e15 || last.abs() > 1e15 {
        return vec![low, high];
    }
    let (first, last) = (first as i64, last as i64);
    (first..=last).take(12).map(|k| k as f64 * step).collect()
}

/// How the numbers of an axis are written: in a unit (thousands, millions…) that suits the
/// largest, with as many decimals as its step needs.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Numbers {
    unit: f64,
    suffix: &'static str,
    decimals: usize,
}

/// The units numbers are shortened to, the largest first.
const UNITS: [(f64, &str); 4] = [(1e12, "T"), (1e9, "B"), (1e6, "M"), (1e3, "k")];

/// The unit numbers up to `largest` are written in. Thousands only from ten thousand on: four
/// figures read well as they are, and a year is no 2.03k.
fn unit(largest: f64) -> (f64, &'static str) {
    UNITS.iter().copied().find(|(unit, _)| largest >= unit.max(1e4)).unwrap_or((1.0, ""))
}

impl Numbers {
    /// How the marks of `scale` are written.
    fn of(scale: &Scale) -> Self {
        let largest = scale.ticks.iter().map(|tick| tick.abs()).fold(0.0, f64::max);
        let (unit, suffix) = unit(largest);
        let step = scale.step / unit;
        let decimals = (0..=6).find(|&d| {
            let scaled = step * 10_f64.powi(d);
            (scaled - scaled.round()).abs() < 1e-6 * scaled.max(1.0)
        });
        Self { unit, suffix, decimals: decimals.unwrap_or(6) as usize }
    }

    /// How a single value is written on its own: three figures at most.
    fn single(value: f64) -> Self {
        let size = value.abs();
        let (unit, suffix) = unit(size);
        let whole = (size / unit).max(1.0).log10().floor() as usize + 1;
        let decimals = if size < 1.0 { 2 } else { 3_usize.saturating_sub(whole) };
        Self { unit, suffix, decimals }
    }

    /// `value`, written.
    fn write(self, value: f64) -> String {
        if value == 0.0 {
            return "0".to_owned();
        }
        let mut written = format!("{:.*}", self.decimals, value / self.unit);
        if written.contains('.') {
            let kept = written.trim_end_matches('0').trim_end_matches('.').len();
            written.truncate(kept);
        }
        if written == "-0" {
            return "0".to_owned();
        }
        // A true minus, which is as wide as a figure and stands level with it.
        if let Some(rest) = written.strip_prefix('-') {
            written = format!("\u{2212}{rest}");
        }
        written + self.suffix
    }
}

/// What tells the series apart: each bar series' fill and each line series' stroke.
fn paints(series: &[Series]) -> Vec<Paint> {
    // One line over bars is drawn in ink, so that it reads over them: the others each take the
    // next colour, in the order they are told.
    let lines = series.iter().filter(|series| series.mark == Mark::Line).count();
    let over_bars = lines == 1 && series.len() > 1;
    let mut parts = 0_u8;
    series
        .iter()
        .map(|series| {
            if series.mark == Mark::Line && over_bars {
                return Paint::Role(Role::Ink);
            }
            parts = parts.saturating_add(1);
            Paint::Role(Role::Part(parts - 1))
        })
        .collect()
}

/// A legend's entry: its swatch and its words.
struct Entry<'a> {
    mark: Mark,
    paint: Paint,
    name: &'a str,
    size: (f32, f32),
}

/// The legend's entries in rows no wider than `room`: each row's entries with where they start
/// in it, and the size of it all.
type Rows<'a> = Vec<Vec<(f32, &'a Entry<'a>)>>;

/// Lays out the legend in rows no wider than `room`.
fn legend_rows<'a>(entries: &'a [Entry<'a>], room: f32) -> (Rows<'a>, (f32, f32)) {
    let mut rows: Rows = Vec::new();
    let (mut x, mut widest, mut tall) = (0.0_f32, 0.0_f32, 0.0_f32);
    for entry in entries {
        let w = SWATCH.0 + SWATCH.1 + entry.size.0;
        if rows.is_empty() || (x > 0.0 && x + w > room) {
            rows.push(Vec::new());
            x = 0.0;
        }
        if let Some(row) = rows.last_mut() {
            row.push((x, entry));
        }
        widest = widest.max(x + w);
        x += w + ENTRY_GAP;
        tall = tall.max(entry.size.1);
    }
    let height = rows.len() as f32 * tall + rows.len().saturating_sub(1) as f32 * ROW_GAP;
    (rows, (widest.ceil(), height.ceil()))
}

/// Draws the legend with its top right corner at `corner`, its rows no wider than `room`.
fn draw_legend(scene: &mut Scene, entries: &[Entry], room: f32, corner: Point) {
    let (rows, _) = legend_rows(entries, room);
    let tall = entries.iter().map(|entry| entry.size.1).fold(0.0, f32::max);
    for (index, row) in rows.iter().enumerate() {
        let row_width = row.last().map_or(0.0, |(x, entry)| x + SWATCH.0 + SWATCH.1 + entry.size.0);
        // Every row ends at the right edge.
        let left = corner.x - row_width;
        let middle = (corner.y + index as f32 * (tall + ROW_GAP) + tall * 0.5).round();
        for (x, entry) in row {
            let x = (left + x).round();
            match entry.mark {
                Mark::Bar => scene.rect(Rect::new(x + 3.0, middle - 5.0, 10.0, 10.0), 2.5, entry.paint, Stroke::NONE),
                Mark::Line => {
                    let stroke = Stroke::new(entry.paint, LINE_WIDTH);
                    scene.line(vec![Point::new(x, middle), Point::new(x + SWATCH.0, middle)], stroke);
                    dot(scene, Point::new(x + SWATCH.0 * 0.5, middle), 3.0, entry.paint);
                }
            }
            let at = Point::new(x + SWATCH.0 + SWATCH.1, middle);
            scene.text_at(at, (Align::Start, Align::Middle), entry.name, Font::SMALL, Role::Muted, None);
        }
    }
}

/// A value's dot on a line: filled with the canvas, ringed in the line's paint.
fn dot(scene: &mut Scene, at: Point, radius: f32, paint: Paint) {
    let rect = Rect::around(at, (2.0 * radius, 2.0 * radius));
    scene.rect(rect, radius, Role::Canvas, Stroke::new(paint, 1.5));
}

/// A bar from `base` to `end` along the axis of numbers and from `from` to `to` across it, its
/// free end rounded: a rounded box, and a square one over the part by the base, so that it
/// stands square on the axis.
fn bar(scene: &mut Scene, horizontal: bool, (from, to): (f32, f32), (base, end): (f32, f32), paint: Paint) {
    let (low, high) = (base.min(end), base.max(end));
    let (length, thick) = (high - low, to - from);
    if length < 0.5 || thick <= 0.0 {
        return;
    }
    let radius = BAR_RADIUS.min(thick * 0.5).min(length);
    let span = |low: f32, high: f32| {
        if horizontal { Rect::new(low, from, high - low, thick) } else { Rect::new(from, low, thick, high - low) }
    };
    scene.rect(span(low, high), radius, paint, Stroke::NONE);
    // The free end is the low one when the bar runs toward less (up the page, or to the left).
    let (square_low, square_high) = if end < base { (low + radius, high) } else { (low, high - radius) };
    if square_high - square_low > 0.0 && radius > 0.0 {
        scene.rect(span(square_low, square_high), 0.0, paint, Stroke::NONE);
    }
}

/// Which categories' names are shown along an upright chart, and how: every one (wrapped at a
/// width, or not) or every n-th; and how tall the tallest is.
struct Shown {
    every: usize,
    wrap: Option<f32>,
    tall: f32,
}

/// How the names of `names` fit under bands `band` wide.
fn shown(measure: &dyn Measure, names: &[String], band: f32) -> Shown {
    let sizes: Vec<(f32, f32)> = names.iter().map(|name| measure.text(name, Font::SMALL, None)).collect();
    let line = measure.text("Hg", Font::SMALL, None).1;
    let widest = sizes.iter().map(|size| size.0).fold(0.0, f32::max);
    let tallest = sizes.iter().map(|size| size.1).fold(line, f32::max);
    let room = (band - 8.0).floor();
    if widest <= room {
        return Shown { every: 1, wrap: None, tall: tallest };
    }
    // Wrapped into two lines at most, when every one then fits.
    if room >= 40.0 {
        let wrapped: Vec<(f32, f32)> = names.iter().map(|name| measure.text(name, Font::SMALL, Some(room))).collect();
        if wrapped.iter().all(|(w, h)| *w <= room + 0.5 && *h <= 2.0 * line + 1.0) {
            let tall = wrapped.iter().map(|size| size.1).fold(line, f32::max);
            return Shown { every: 1, wrap: Some(room), tall };
        }
    }
    let every = ((widest + 12.0) / band.max(1.0)).ceil().max(1.0) as usize;
    Shown { every, wrap: None, tall: tallest }
}

/// Where the bars of a category stand across its band: the first's offset from the band's
/// start, each one's thickness, and the gap between them, for `bars` series.
fn slots(band: f32, bars: usize) -> (f32, f32, f32) {
    if bars == 0 {
        return (0.0, 0.0, 0.0);
    }
    let share = if bars == 1 { 0.6 } else { 0.78 };
    let gap = if bars == 1 { 0.0 } else { BAR_GAP.min((band * 0.06).floor()) };
    let thick = ((band * share - gap * (bars - 1) as f32) / bars as f32).clamp(1.0, WIDEST_BAR).floor();
    let group = thick * bars as f32 + gap * (bars - 1) as f32;
    ((band - group) * 0.5, thick, gap)
}

impl XyChart {
    /// The categories' names, as many as there are places.
    fn names(&self) -> Vec<String> {
        let longest = self.series.iter().map(|series| series.values.len()).max().unwrap_or(0);
        match &self.across {
            Across::Named(names) => names.clone(),
            Across::Unsaid => (1..=longest).map(|n| n.to_string()).collect(),
            Across::Range(low, high) => {
                // Spread over the values as Mermaid does: the first at the low end, the last at the high.
                let step = (high - low) / (longest.max(2) - 1) as f64;
                let scale = Scale { low: *low, high: *high, step, ticks: vec![*low, *high] };
                let numbers = Numbers::of(&scale);
                (0..longest).map(|n| numbers.write(low + step * n as f64)).collect()
            }
        }
    }

    /// The scale of the axis of numbers, over the values of the first `count` places.
    fn scale(&self, count: usize) -> Scale {
        if let Some((low, high)) = self.y_range {
            return Scale::within(low, high);
        }
        let values = self.series.iter().flat_map(|series| series.values.iter().take(count).flatten().copied());
        let (least, most) = values.fold((0.0_f64, 0.0_f64), |(least, most), value| (least.min(value), most.max(value)));
        Scale::holding(least, most)
    }

    /// The bar series, by their place among all series.
    fn bars(&self) -> Vec<usize> {
        (0..self.series.len()).filter(|&index| self.series[index].mark == Mark::Bar).collect()
    }
}

impl Chart for XyChart {
    fn layout(&self, measure: &dyn Measure, width: f32) -> Scene {
        let names = self.names();
        let count = names.len();
        if count == 0 || self.series.iter().all(|series| series.values.iter().take(count).all(Option::is_none)) {
            return Scene::default();
        }
        let room = if width.is_finite() { width.clamp(NARROWEST + 60.0, WIDEST) } else { WIDEST };
        let scale = self.scale(count);
        let paints = paints(&self.series);
        let entries: Vec<Entry> = self
            .series
            .iter()
            .zip(&paints)
            .filter(|(series, _)| !series.name.is_empty())
            .map(|(series, paint)| Entry {
                mark: series.mark,
                paint: *paint,
                name: &series.name,
                size: measure.text(&series.name, Font::SMALL, None),
            })
            .collect();
        let frame =
            Frame { measure, room, names: &names, scale: &scale, numbers: Numbers::of(&scale), entries: &entries };
        let mut scene = Scene::default();
        if self.horizontal {
            self.lay_level(&mut scene, &frame, &paints);
        } else {
            self.lay_upright(&mut scene, &frame, &paints);
        }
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

/// What both ways of laying a chart out are handed.
struct Frame<'a> {
    measure: &'a dyn Measure,
    room: f32,
    names: &'a [String],
    scale: &'a Scale,
    numbers: Numbers,
    entries: &'a [Entry<'a>],
}

impl Frame<'_> {
    /// The row over the plot, from `left` to `right`: an axis's name at the left, the legend at
    /// the right (under the name when both do not fit). Returns how tall it is, gap included.
    fn head(&self, scene: &mut Scene, (left, right): (f32, f32), caption: &str) -> f32 {
        let named = look::caption(self.measure, caption);
        let width = right - left;
        let (_, (legend_w, legend_h)) = legend_rows(self.entries, width);
        let beside = named.0 <= 0.0 || legend_w <= 0.0 || named.0 + 32.0 + legend_w <= width;
        let legend_top = if beside { 0.0 } else { (named.1 + ROW_GAP).ceil() };
        let row = if beside { named.1.max(legend_h) } else { named.1 };
        if named.0 > 0.0 {
            let at = Point::new(left, ((row - named.1) * 0.5).round());
            scene.text_at(at, (Align::Start, Align::Start), caption, Font::CAPTION, Role::Faint, None);
        }
        if !self.entries.is_empty() {
            let top = if beside { ((row - legend_h) * 0.5).round() } else { legend_top };
            draw_legend(scene, self.entries, width, Point::new(right, top));
        }
        let tall = if beside { row } else { legend_top + legend_h };
        if tall > 0.0 { (tall + HEAD_GAP).ceil() } else { 0.0 }
    }

    /// The widest value written at a bar's end, when they are few enough to be written.
    fn written(&self, chart: &XyChart) -> Option<f32> {
        let count = self.names.len();
        let values: Vec<f64> = chart
            .bars()
            .into_iter()
            .flat_map(|index| chart.series[index].values.iter().take(count).flatten().copied())
            .collect();
        if values.is_empty() || values.len() > WRITTEN {
            return None;
        }
        let widest = values
            .iter()
            .map(|value| self.measure.text(&Numbers::single(*value).write(*value), Font::SMALL, None).0)
            .fold(0.0, f32::max);
        Some(widest)
    }

    /// Marks for where the scale's numbers stand, written.
    fn ticks(&self) -> Vec<(f64, String)> {
        self.scale.ticks.iter().map(|tick| (*tick, self.numbers.write(*tick))).collect()
    }

    /// How big a line's dots are for this many places: none when there are very many.
    fn dot_radius(&self) -> f32 {
        match self.names.len() {
            0..=24 => 3.0,
            25..=48 => 2.25,
            _ => 0.0,
        }
    }
}

impl XyChart {
    /// Lays out an upright chart: categories across, numbers up the left.
    fn lay_upright(&self, scene: &mut Scene, frame: &Frame, paints: &[Paint]) {
        let measure = frame.measure;
        let count = frame.names.len();
        let ticks = frame.ticks();
        let column = ticks.iter().map(|(_, name)| measure.text(name, Font::SMALL, None).0).fold(0.0, f32::max).ceil();
        let left = column + TICK_GAP;
        let plot_w = (frame.room - left).min(count as f32 * BAND).max(NARROWEST).round();

        let head = frame.head(scene, (0.0, left + plot_w), &self.y_name);
        let written = frame.written(self);
        let line_h = measure.text("0", Font::SMALL, None).1;
        // Room over the plot for a value written over a bar that reaches its top.
        let top = head + if written.is_some() { (line_h * 0.5).ceil() } else { 0.0 };
        let plot = Rect::new(left, top, plot_w, PLOT_TALL);
        let y_of = |value: f64| (plot.bottom() - frame.scale.along(value) * plot.h).round();
        // A line one pixel wide is sharp when it lies between two rows of pixels.
        let zero = y_of(0.0_f64.clamp(frame.scale.low, frame.scale.high)) + 0.5;

        for (tick, name) in &ticks {
            let y = y_of(*tick) + 0.5;
            if (y - zero).abs() > 0.5 {
                scene.line(vec![Point::new(plot.x, y), Point::new(plot.right(), y)], look::guide());
            }
            let at = Point::new(plot.x - TICK_GAP, y);
            scene.text_at(at, (Align::End, Align::Middle), name.clone(), Font::SMALL, Role::Muted, None);
        }

        let band = plot.w / count as f32;
        let bars = self.bars();
        let (offset, thick, gap) = slots(band, bars.len());
        let mut ends = Vec::new();
        for (slot, &index) in bars.iter().enumerate() {
            for (place, value) in self.series[index].values.iter().take(count).enumerate() {
                let Some(value) = value else { continue };
                let from = (plot.x + place as f32 * band + offset + slot as f32 * (thick + gap)).round();
                let end = y_of(*value);
                bar(scene, false, (from, from + thick), (zero, end), paints[index]);
                ends.push((from + thick * 0.5, end, *value));
            }
        }
        scene.line(vec![Point::new(plot.x, zero), Point::new(plot.right(), zero)], look::outline());

        let radius = frame.dot_radius();
        let place_of = |place: usize, value| Point::new(plot.x + (place as f32 + 0.5) * band, y_of(value));
        let lines = self.draw_lines(scene, count, paints, radius, place_of);
        let reach = radius + 6.0;
        // Over the point, under it, then over and under to either side of it.
        let sides = [
            ((0.0, -reach), (Align::Middle, Align::End)),
            ((0.0, reach), (Align::Middle, Align::Start)),
            ((-SHIFT, -reach), (Align::End, Align::End)),
            ((SHIFT, -reach), (Align::Start, Align::End)),
            ((-SHIFT, reach), (Align::End, Align::Start)),
            ((SHIFT, reach), (Align::Start, Align::Start)),
        ];
        let named = name_points(scene, measure, &lines, sides, plot);

        // The values at the bars' ends, when they are few and fit over their bars.
        if written.is_some_and(|widest| widest <= thick + gap + 12.0) {
            let values = ends.into_iter().map(|(x, end, value)| {
                let up = value >= 0.0;
                let at = Point::new(x, if up { end - 5.0 } else { end + 5.0 });
                (at, (Align::Middle, if up { Align::End } else { Align::Start }), value)
            });
            write_values(scene, measure, values.collect(), &lines, &named);
        }

        // The categories' names under the plot, and the axis's name under them.
        let shown = shown(measure, frame.names, band);
        let under = plot.bottom() + NAME_GAP;
        for (place, name) in frame.names.iter().enumerate().filter(|(place, _)| place % shown.every == 0) {
            let at = Point::new((plot.x + (place as f32 + 0.5) * band).round(), under);
            scene.text_at(at, (Align::Middle, Align::Start), name.clone(), Font::SMALL, Role::Muted, shown.wrap);
        }
        if look::caption(measure, &self.x_name).0 > 0.0 {
            let at = Point::new(plot.center().x.round(), (under + shown.tall + CAPTION_GAP).round());
            scene.text_at(at, (Align::Middle, Align::Start), self.x_name.clone(), Font::CAPTION, Role::Faint, None);
        }
    }

    /// Draws the line series through the first `count` categories, each value where `place_of` puts it.
    /// Returns the places of each series and the names they were given.
    fn draw_lines(
        &self,
        scene: &mut Scene,
        count: usize,
        paints: &[Paint],
        radius: f32,
        place_of: impl Fn(usize, f64) -> Point,
    ) -> Vec<Line<'_>> {
        let series = self.series.iter().zip(paints).filter(|(series, _)| series.mark == Mark::Line);
        let drawn = series.map(|(series, paint)| {
            let values = series.values.iter().take(count).enumerate();
            let places: Vec<_> = values.map(|(place, value)| value.map(|value| place_of(place, value))).collect();
            draw_line(scene, &places, *paint, radius);
            (places, series.labels.as_slice())
        });
        drawn.collect()
    }

    /// Lays out a level chart: categories down the left, numbers along the bottom.
    fn lay_level(&self, scene: &mut Scene, frame: &Frame, paints: &[Paint]) {
        let measure = frame.measure;
        let count = frame.names.len();
        let sizes: Vec<(f32, f32)> =
            frame.names.iter().map(|name| measure.text(name, Font::SMALL, Some(SIDE_WRAP))).collect();
        let column = sizes.iter().map(|size| size.0).fold(0.0, f32::max).ceil();
        let left = column + TICK_GAP + 4.0;
        let bars = self.bars();
        let thick = if bars.len() <= 1 { BAR_THICK.0 } else { BAR_THICK.1 };
        let block = bars.len() as f32 * thick + bars.len().saturating_sub(1) as f32 * BAR_GAP;
        let tallest = sizes.iter().map(|size| size.1).fold(0.0, f32::max);
        let band = (block + 14.0).max(28.0).max(tallest + 8.0).round();
        let written = frame.written(self);
        // Room at the right for a value written after a bar that reaches the end.
        let after = written.map_or(0.0, |widest| (widest + 8.0).ceil());
        let plot_w = (frame.room - left - after).max(NARROWEST).round();

        let head = frame.head(scene, (0.0, left + plot_w + after), &self.x_name);
        let plot = Rect::new(left, head, plot_w, band * count as f32);
        let x_of = |value: f64| (plot.x + frame.scale.along(value) * plot.w).round();
        let zero = x_of(0.0_f64.clamp(frame.scale.low, frame.scale.high)) + 0.5;

        for (tick, name) in &frame.ticks() {
            let x = x_of(*tick) + 0.5;
            if (x - zero).abs() > 0.5 {
                scene.line(vec![Point::new(x, plot.y), Point::new(x, plot.bottom())], look::guide());
            }
            let at = Point::new(x, plot.bottom() + TICK_GAP);
            scene.text_at(at, (Align::Middle, Align::Start), name.clone(), Font::SMALL, Role::Muted, None);
        }

        let start = ((band - block) * 0.5).round();
        let mut ends = Vec::new();
        for (slot, &index) in bars.iter().enumerate() {
            for (place, value) in self.series[index].values.iter().take(count).enumerate() {
                let Some(value) = value else { continue };
                let from = plot.y + place as f32 * band + start + slot as f32 * (thick + BAR_GAP);
                let end = x_of(*value);
                bar(scene, true, (from, from + thick), (zero, end), paints[index]);
                ends.push((from + thick * 0.5, end, *value));
            }
        }
        scene.line(vec![Point::new(zero, plot.y), Point::new(zero, plot.bottom())], look::outline());

        let radius = frame.dot_radius();
        let place_of = |place: usize, value| Point::new(x_of(value), plot.y + (place as f32 + 0.5) * band);
        let lines = self.draw_lines(scene, count, paints, radius, place_of);
        let reach = radius + 6.0;
        // After the point, before it, then after and before it a little higher or lower.
        let beside = [
            ((reach, 0.0), (Align::Start, Align::Middle)),
            ((-reach, 0.0), (Align::End, Align::Middle)),
            ((reach, -SHIFT), (Align::Start, Align::End)),
            ((reach, SHIFT), (Align::Start, Align::Start)),
            ((-reach, -SHIFT), (Align::End, Align::End)),
            ((-reach, SHIFT), (Align::End, Align::Start)),
        ];
        let named = name_points(scene, measure, &lines, beside, plot);

        if written.is_some() {
            let values = ends.into_iter().map(|(y, end, value)| {
                let onward = value >= 0.0;
                let at = Point::new(if onward { end + 6.0 } else { end - 6.0 }, y);
                (at, (if onward { Align::Start } else { Align::End }, Align::Middle), value)
            });
            write_values(scene, measure, values.collect(), &lines, &named);
        }

        // The categories' names at the left, each level with its band.
        for (place, name) in frame.names.iter().enumerate() {
            let at = Point::new(plot.x - TICK_GAP - 4.0, (plot.y + (place as f32 + 0.5) * band).round());
            scene.text_at(at, (Align::End, Align::Middle), name.clone(), Font::SMALL, Role::Muted, Some(SIDE_WRAP));
        }
        if look::caption(measure, &self.y_name).0 > 0.0 {
            let line_h = measure.text("0", Font::SMALL, None).1;
            let at = Point::new(plot.center().x.round(), (plot.bottom() + TICK_GAP + line_h + CAPTION_GAP).round());
            scene.text_at(at, (Align::Middle, Align::Start), self.y_name.clone(), Font::CAPTION, Role::Faint, None);
        }
    }
}

/// The values written at the bars' ends, each on a plate of the canvas so that a grid line it
/// stands on does not run through it: all of them, or none where a line of `lines` would run
/// through one or a point's words (`named`) stand there, since a few of them would mislead.
fn write_values(
    scene: &mut Scene,
    measure: &dyn Measure,
    values: Vec<(Point, (Align, Align), f64)>,
    lines: &[Line],
    named: &[Rect],
) {
    let values: Vec<(Point, (Align, Align), String)> =
        values.into_iter().map(|(at, align, value)| (at, align, Numbers::single(value).write(value))).collect();
    let clear = values.iter().all(|(at, align, words)| {
        let rect = plate(measure, *at, *align, words);
        !crossed(lines, rect) && !named.iter().any(|other| other.overlaps(rect))
    });
    if clear {
        for (at, align, words) in &values {
            plated(scene, measure, *at, *align, words);
        }
    }
}

/// The points of a line series, and the words each carries.
type Line<'a> = (Vec<Option<Point>>, &'a [String]);

/// Whether one of `lines` runs through `rect`.
fn crossed(lines: &[Line], rect: Rect) -> bool {
    lines.iter().any(|(places, _)| {
        places.windows(2).any(|pair| matches!(pair, [Some(a), Some(b)] if look::crosses(*a, *b, rect)))
    })
}

/// Words standing at `at`, on a plate of the canvas so that a grid line under them does not run
/// through them.
fn plated(scene: &mut Scene, measure: &dyn Measure, at: Point, align: (Align, Align), words: &str) {
    scene.rect(plate(measure, at, align, words), 3.0, Role::Canvas, Stroke::NONE);
    scene.text_at(at, align, words.to_owned(), Font::SMALL, Role::Muted, None);
}

/// The plate under `words` standing at `at`.
fn plate(measure: &dyn Measure, at: Point, align: (Align, Align), words: &str) -> Rect {
    let (w, h) = measure.text(words, Font::SMALL, None);
    let back = |align: Align, size: f32| match align {
        Align::Start => 0.0,
        Align::Middle => size * 0.5,
        Align::End => size,
    };
    Rect::new(at.x - back(align.0, w), at.y - back(align.1, h), w, h).grown(2.0)
}

/// A way from a point to where its words stand, and how they are set there.
type Side = ((f32, f32), (Align, Align));

/// How far to the side of its point words stand that have no room straight over or under it.
const SHIFT: f32 = 4.0;

/// The words the points of `lines` carry, each on the first of `sides` where it stands in the
/// `plot`, no line runs through it and no other words stand; on the first where none is free.
/// Drawn over the lines, so that words are never crossed out. Gives where they stand.
fn name_points(scene: &mut Scene, measure: &dyn Measure, lines: &[Line], sides: [Side; 6], plot: Rect) -> Vec<Rect> {
    let mut taken: Vec<Rect> = Vec::new();
    for (places, labels) in lines {
        for (place, label) in places.iter().zip(*labels) {
            let (Some(place), false) = (place, label.is_empty()) else { continue };
            let stands = |((dx, dy), align): Side| {
                let at = Point::new(place.x + dx, place.y + dy);
                (at, align, plate(measure, at, align, label))
            };
            let free = sides.into_iter().map(stands).find(|(.., rect)| {
                plot.holds(*rect, 2.0) && !crossed(lines, *rect) && !taken.iter().any(|other| other.overlaps(*rect))
            });
            let (at, align, rect) = free.unwrap_or_else(|| stands(sides[0]));
            taken.push(rect);
            plated(scene, measure, at, align, label);
        }
    }
    taken
}

/// A line series through its points, broken where a value is missing, with a dot of `radius`
/// at each value (a value standing alone gets one in any case, or it would not show).
fn draw_line(scene: &mut Scene, points: &[Option<Point>], paint: Paint, radius: f32) {
    let stroke = Stroke::new(paint, LINE_WIDTH);
    for run in points.split(Option::is_none) {
        let run: Vec<Point> = run.iter().flatten().copied().collect();
        if run.len() == 1 && radius <= 0.0 {
            dot(scene, run[0], 2.5, paint);
        }
        scene.line(run, stroke);
    }
    if radius > 0.0 {
        for point in points.iter().flatten() {
            dot(scene, *point, radius, paint);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Roughly;

    fn parsed(text: &str) -> (XyChart, String, Vec<crate::Problem>) {
        let header = text.lines().next().unwrap_or_default().split_once(' ').map_or("", |(_, rest)| rest);
        let lines: Vec<crate::Line> = text
            .lines()
            .enumerate()
            .skip(1)
            .filter(|(_, line)| !line.trim().is_empty())
            .map(|(index, line)| crate::Line { number: index + 1, indent: 0, text: line.trim() })
            .collect();
        let mut source = Source { header, lines, problems: Vec::new() };
        let mut title = String::new();
        let chart = read(&mut source, &mut title);
        (chart, title, source.problems)
    }

    fn words(scene: &Scene) -> Vec<&str> {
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
    fn every_line_is_read() {
        let (chart, title, problems) = parsed(
            "xychart-beta horizontal\n title \"Sales, by month\"\n x-axis \"Month\" [jan, \"feb, late\", mar]\n \
             y-axis \"Revenue (k$)\" 0 --> 120\n bar \"Actual [net]\" [10, 20.5, -3]\n line [5, x, 1e3]\n line Target [1,2,3]",
        );
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].text.contains("no number") && problems[0].line == 6);
        assert_eq!(title, "Sales, by month");
        assert!(chart.horizontal);
        assert_eq!((chart.x_name.as_str(), chart.y_name.as_str()), ("Month", "Revenue (k$)"));
        assert_eq!(chart.across, Across::Named(vec!["jan".into(), "feb, late".into(), "mar".into()]));
        assert_eq!(chart.y_range, Some((0.0, 120.0)));
        assert_eq!(chart.series.len(), 3);
        assert_eq!(
            (chart.series[0].mark, chart.series[0].name.as_str(), &chart.series[0].values),
            (Mark::Bar, "Actual [net]", &vec![Some(10.0), Some(20.5), Some(-3.0)])
        );
        assert_eq!(chart.series[1].values, [Some(5.0), None, Some(1000.0)]);
        assert_eq!((chart.series[2].mark, chart.series[2].name.as_str()), (Mark::Line, "Target"));
        // A range across, an axis with only a name, and `horizontal` on a line of its own.
        let (chart, _, problems) = parsed("xychart\n x-axis Year 2000 --> 2030\n y-axis Count\n line [1, 2, 3, 4]");
        assert_eq!(problems, []);
        assert_eq!((chart.x_name.as_str(), chart.y_name.as_str(), chart.y_range), ("Year", "Count", None));
        assert_eq!(chart.names(), ["2000", "2010", "2020", "2030"]);
        let (chart, _, _) = parsed("xychart-beta\n horizontal\n y-axis 10 --> 0\n bar [1, 2]");
        assert!(chart.horizontal && chart.names() == ["1", "2"] && chart.y_range == Some((0.0, 10.0)));
    }

    #[test]
    fn a_point_of_a_line_may_carry_words_of_its_own() {
        // Mermaid's docs: a quoted label after a value; on a bar it is read and not drawn.
        let text =
            "xychart\n x-axis [Q1, Q2, Q3, Q4]\n line [25 \"Launch\", 45, 72, 90 \"Target Hit\"]\n bar [1 \"no\", 2]";
        let (chart, _, problems) = parsed(text);
        assert_eq!(problems, []);
        assert_eq!(chart.series[0].values, [Some(25.0), Some(45.0), Some(72.0), Some(90.0)]);
        assert_eq!(chart.series[0].labels, ["Launch", "", "", "Target Hit"]);
        for horizontal in ["", " horizontal"] {
            let scene = crate::parse(&text.replacen("xychart", &format!("xychart{horizontal}"), 1))
                .unwrap()
                .layout(&Roughly, 720.0);
            let words: Vec<&str> = scene
                .items
                .iter()
                .filter_map(|item| if let Item::Text { text, .. } = item { Some(text.as_str()) } else { None })
                .collect();
            assert!(words.contains(&"Launch") && words.contains(&"Target Hit") && !words.contains(&"no"), "{words:?}");
        }
    }

    #[test]
    fn what_makes_no_sense_is_said_and_the_rest_is_drawn() {
        let (chart, _, problems) = parsed(
            "xychart-beta sideways\n bar 1, 2\n bar [1, 2\n y-axis [a, b]\n x-axis 5 --> 5\n pie [1]\n \
             bar [NaN, inf, 1e308, -1e400, 3]\n line [4, 5]",
        );
        let lines: Vec<usize> = problems.iter().map(|problem| problem.line).collect();
        assert_eq!(lines, [1, 2, 3, 4, 5, 6, 7, 7, 7, 7], "{problems:?}");
        assert_eq!(chart.series.len(), 2);
        assert_eq!(chart.series[0].values, [None, None, Some(LIMIT), None, Some(3.0)]);
        let scene = chart.layout(&Roughly, 720.0);
        assert!(scene.bounds(&Roughly).is_some_and(|bounds| bounds.w.is_finite() && bounds.h.is_finite()));
    }

    #[test]
    fn hostile_text_never_panics_and_stays_finite() {
        let many = (0..5000).map(|n| n.to_string()).collect::<Vec<_>>().join(", ");
        let texts = [
            "xychart-beta".to_owned(),
            "xychart-beta\n bar []".to_owned(),
            "xychart-beta\n bar [0, 0, 0]".to_owned(),
            "xychart-beta\n bar [-5, -5]".to_owned(),
            "xychart-beta\n y-axis 1e-300 --> 2e-300\n bar [1]".to_owned(),
            "xychart-beta\n y-axis -1e15 --> 1e15\n line [1e15, -1e15]".to_owned(),
            "xychart-beta\n bar [0.000001, 0.000002]".to_owned(),
            "xychart-beta\n x-axis 1e-300 --> 1e15\n line [1, 2, 3]".to_owned(),
            format!("xychart-beta\n x-axis [{many}]\n bar [{many}]\n line [{many}]"),
            format!("xychart-beta horizontal\n bar [{many}]"),
            "xychart-beta\n x-axis [\"é漢字🙂\", \"\", \",\"]\n bar \"🙂\" [1, 2, 3]".to_owned(),
            format!("xychart-beta\n{}", " bar [1]\n".repeat(40)),
            "xychart-beta\n bar [\"\"\"]\n line \"[]\" [1]\n x-axis \"a\" [".to_owned(),
        ];
        for text in &texts {
            let (chart, _, _) = parsed(text);
            for width in [f32::NAN, 0.0, 300.0, 720.0, 1e9] {
                let scene = chart.layout(&Roughly, width);
                if let Some(bounds) = scene.bounds(&Roughly) {
                    assert!(bounds.w.is_finite() && bounds.h.is_finite() && bounds.w < 20_000.0, "{text:.40}");
                }
                assert!(scene.items.len() < 6000, "{text:.40}");
            }
        }
    }

    #[test]
    fn a_scale_is_pleasant_and_holds_its_values() {
        let scale = Scale::holding(0.0, 9800.0);
        assert_eq!(scale.ticks, [0.0, 2500.0, 5000.0, 7500.0, 10_000.0]);
        let numbers = Numbers::of(&scale);
        let written: Vec<String> = scale.ticks.iter().map(|tick| numbers.write(*tick)).collect();
        assert_eq!(written, ["0", "2.5k", "5k", "7.5k", "10k"]);
        let negative = Scale::holding(-32.0, 47.0);
        assert!(negative.low <= -32.0 && negative.high >= 47.0 && negative.ticks.contains(&0.0));
        assert!((4..=7).contains(&negative.ticks.len()), "{negative:?}");
        let small = Scale::holding(0.0, 0.37);
        assert_eq!(Numbers::of(&small).write(small.ticks[1]), "0.1");
        let given = Scale::within(4000.0, 11_000.0);
        assert!(given.ticks.iter().all(|tick| (4000.0..=11_000.0).contains(tick)) && given.ticks.len() >= 3);
        for (low, high) in [(0.0, 1e-300), (-LIMIT, LIMIT), (0.0, 1.0), (3.0, 3.000_001)] {
            let scale = Scale::holding(low, high);
            assert!(scale.ticks.len() <= 12 && scale.low <= low && scale.high >= high, "{scale:?}");
            assert!(Scale::within(low, high).ticks.len() <= 12);
        }
        assert_eq!(Numbers::single(12_345.0).write(12_345.0), "12.3k");
        assert_eq!(Numbers::single(-0.5).write(-0.5), "\u{2212}0.5");
        assert_eq!(Numbers::single(950.0).write(950.0), "950");
    }

    #[test]
    fn words_at_points_stand_clear_of_the_lines_and_of_other_words() {
        // The second point lies on the axis with the line climbing away from it: its words fit
        // neither over it (the line), nor under it (the names of the axis).
        let (chart, _, problems) = parsed(
            "xychart-beta\n x-axis [2018, 2019, 2020, 2021, 2022, 2023]\n y-axis 0 --> 600\n              line [1 \"BERT\", 2 \"GPT-2\", 175 \"GPT-3\", 178, 540 \"PaLM\", 560]\n bar [10, 40, 120, 200, 380, 500]",
        );
        assert_eq!(problems, []);
        let scene = chart.layout(&Roughly, 728.0);
        let said = words(&scene);
        assert!(
            said.contains(&"GPT-2") && !said.contains(&"380"),
            "the bars' values would stand in the line: {said:?}"
        );
        let boxes: Vec<Rect> = scene
            .items
            .iter()
            .filter(|item| matches!(item, Item::Text { .. }))
            .filter_map(|item| Scene { items: vec![item.clone()], ..Scene::default() }.bounds(&Roughly))
            .collect();
        for (a, first) in boxes.iter().enumerate() {
            for second in &boxes[a + 1..] {
                assert!(!first.grown(-1.0).overlaps(second.grown(-1.0)), "{first:?} {second:?}");
            }
        }
        let line: Vec<Point> = scene
            .items
            .iter()
            .find_map(|item| match item {
                Item::Line { points, .. } if points.len() == 6 => Some(points.clone()),
                _ => None,
            })
            .expect("the line");
        let named = &boxes[boxes.len() - 4..];
        for pair in line.windows(2) {
            assert!(named.iter().all(|rect| !look::crosses(pair[0], pair[1], *rect)), "{pair:?} {named:?}");
        }
    }

    #[test]
    fn a_chart_is_drawn_with_everything_in_its_place() {
        let (chart, _, problems) = parsed(
            "xychart-beta\n x-axis \"Quarter\" [Q1, Q2, Q3, Q4]\n y-axis \"Revenue\"\n \
             bar \"Revenue\" [120, 180, -40, 260]\n line \"Target\" [150, 150, 150, 150]",
        );
        assert_eq!(problems, []);
        let scene = chart.layout(&Roughly, 728.0);
        let said = words(&scene);
        for word in ["Q1", "Q4", "Quarter", "Revenue", "Target", "0"] {
            assert!(said.contains(&word), "{word} in {said:?}");
        }
        // Four bars are few enough to be written at, but the line would run through a value:
        // then none is written, and without the line all are.
        assert!(!said.contains(&"260") && !said.contains(&"120"), "{said:?}");
        let (alone, ..) = parsed("xychart-beta\n x-axis [Q1, Q2, Q3, Q4]\n bar [120, 180, -40, 260]");
        let alone = alone.layout(&Roughly, 728.0);
        let said = words(&alone);
        assert!(said.contains(&"260") && said.contains(&"\u{2212}40"), "{said:?}");
        // No words lie on other words.
        let boxes: Vec<Rect> = scene
            .items
            .iter()
            .filter(|item| matches!(item, Item::Text { .. }))
            .filter_map(|item| Scene { items: vec![item.clone()], ..Scene::default() }.bounds(&Roughly))
            .collect();
        for (a, first) in boxes.iter().enumerate() {
            for second in &boxes[a + 1..] {
                assert!(!first.grown(-1.0).overlaps(second.grown(-1.0)), "{first:?} {second:?}");
            }
        }
        // A negative value's bar hangs below the line at zero.
        let zero = scene
            .items
            .iter()
            .find_map(|item| match item {
                Item::Line { points, stroke } if stroke.paint == Paint::Role(Role::Stroke) => Some(points[0].y),
                _ => None,
            })
            .unwrap();
        let hangs = scene.items.iter().any(|item| {
            matches!(item, Item::Rect { rect, fill: Paint::Role(Role::Part(_)), .. } if rect.y >= zero - 1.0 && rect.h > 10.0)
        });
        assert!(hangs);
        // Level, the same chart keeps its words.
        let (level, _, _) = parsed("xychart-beta horizontal\n x-axis [alpha, beta]\n bar [3, 4]");
        let scene = level.layout(&Roughly, 728.0);
        assert!(words(&scene).contains(&"alpha") && words(&scene).contains(&"beta"));
    }

    #[test]
    fn many_categories_show_every_nth_name() {
        let names: Vec<String> = (0..24).map(|n| format!("Week number {n}")).collect();
        let crowded = shown(&Roughly, &names, 28.0);
        assert!(crowded.every > 1 && crowded.wrap.is_none());
        let few: Vec<String> = ["Jan", "Feb"].map(String::from).to_vec();
        assert_eq!(shown(&Roughly, &few, 80.0).every, 1);
    }

    #[test]
    fn the_samples_read_without_a_problem() {
        for (name, text) in samples("xychart-") {
            let diagram = crate::parse(&text).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(diagram.problems, [], "{name}");
            let scene = diagram.layout(&Roughly, 760.0);
            assert!(scene.width > 100.0 && scene.width <= 800.0, "{name}: {}", scene.width);
        }
    }

    /// The samples whose file names start with `prefix`, with their text.
    fn samples(prefix: &str) -> Vec<(String, String)> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
        let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
        let mut found: Vec<(String, String)> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(prefix)))
            .filter_map(|path| Some((path.display().to_string(), std::fs::read_to_string(&path).ok()?)))
            .collect();
        found.sort();
        found
    }
}
