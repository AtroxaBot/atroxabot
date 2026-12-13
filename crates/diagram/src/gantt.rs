//! Gantt charts (`gantt`): tasks over time, each a bar on a row of its own under a calendar
//! axis, gathered in sections.
//!
//! What is read: `title`, `dateFormat` (the tokens `YYYY YY MMMM MMM MM M DD Do D HH H hh h mm m
//! ss s SSS A a X x`; `YYYY-MM-DD` when none is given), `axisFormat` (`%Y %y %m %d %e %b %B %a %A
//! %H %I %M %S %p %j %%`, `-` after the `%` for no padding), `tickInterval` (`1day`, `2week`,
//! `1month`…), `excludes` (`weekends`, day names, dates) with `includes` and `weekend friday`,
//! `weekday`, `inclusiveEndDates`, `section`, and tasks `Name :tags, id, start, end` where the
//! tags are `done`, `active`, `crit`, `milestone` and `vert` in any mix, the start is a date or
//! `after id…` (or left out: after the task before), and the end is a date, a length (`3d`,
//! `2w`, `12h`, `30m`, `1M`, `1y`…) or `until id…`. A length counts working days only: an
//! excluded day on the way pushes the end a day on, and a task that follows another starts on
//! the next day worked. `todayMarker`, `topAxis`, `displayMode`,
//! `click` and `call` are passed over: nothing here reads the clock, so the picture is the same
//! tomorrow, and a diagram starts nothing.
//!
//! How a bar is painted says how its task stands, from quietest to loudest: done is the node's
//! fill under an outline (finished, it recedes); planned is the chart's colour, faint
//! (`Role::Soft`); active is that colour whole (`Role::Part`); critical is the colour of what is
//! wrong (`Role::Bad`). A task both done and critical keeps the done fill under a critical
//! outline, so that it reads as finished and still stands out. A milestone is a diamond painted
//! the same way, its date beside it.

use std::collections::{HashMap, HashSet};

use crate::look;
use crate::scene::{Align, Dash, Font, Measure, Paint, Point, Rect, Role, Scene, Stroke};
use crate::text;
use crate::{Chart, Source};

/// The most tasks read: more are left out, and said.
const MOST: usize = 400;
/// The most sections read.
const SECTIONS: usize = 100;
/// A minute, an hour and a day, in seconds.
const MINUTE: i64 = 60;
const HOUR: i64 = 3_600;
const DAY: i64 = 86_400;
/// The longest a task may last, in days.
const LONGEST: i64 = 5_000;
/// The years a date may fall in.
const YEARS: (i64, i64) = (1900, 2200);
/// How tall a task's row is, at least.
const ROW: f32 = 28.0;
/// How tall a bar is in its row, and how round its corners are.
const BAR: (f32, f32) = (16.0, 4.0);
/// Half the width of a milestone's diamond.
const DIAMOND: f32 = 7.0;
/// How tall the band of the axis's labels is, over the rows.
const AXIS: f32 = 26.0;
/// How tall a section's caption row is.
const CAPTION_ROW: f32 = 26.0;
/// Room before a section, after the one above it.
const SECTION_GAP: f32 = 8.0;
/// Between the names and the chart.
const GUTTER: f32 = 20.0;
/// The chart is never narrower than this: below it the scene grows wider than it was given.
const NARROWEST: f32 = 320.0;
/// Nor wider than this, however much room there is.
const WIDEST: f32 = 1100.0;
/// Between a tick's line and its label, and the least room between two labels.
const TICK_PAD: (f32, f32) = (5.0, 14.0);
/// The least room between two ticks, so that the grid stays calm.
const SPACING: f64 = 64.0;
/// The most ticks drawn.
const TICKS: usize = 400;

/// A moment: seconds from the start of 1970-01-01, on the calendar with no time zone.
type Moment = i64;

/// How a task stands, as its tags say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Tags {
    done: bool,
    active: bool,
    crit: bool,
    milestone: bool,
    /// A line down the chart at a moment, not a bar.
    vert: bool,
}

/// How long something lasts: on the clock, or on the calendar (months).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Length {
    Seconds(i64),
    Months(i64),
}

/// Where a task starts, as written.
#[derive(Debug, Clone, PartialEq)]
enum Start {
    At(Moment),
    After(Vec<String>),
    /// Where the task before it ends.
    Previous,
}

/// Where a task ends, as written.
#[derive(Debug, Clone, PartialEq)]
enum End {
    At(Moment),
    Lasting(Length),
    Until(Vec<String>),
}

/// A task as written, before the date format is known.
#[derive(Debug, Clone, PartialEq)]
struct Written {
    name: String,
    section: Option<usize>,
    tags: Tags,
    id: Option<String>,
    start: String,
    end: String,
    line: usize,
}

/// A task, placed in time.
#[derive(Debug, Clone, PartialEq)]
struct Task {
    name: String,
    section: Option<usize>,
    tags: Tags,
    start: Moment,
    end: Moment,
}

/// The days that are not worked: they are shaded, and a task's length skips them.
#[derive(Debug, Clone, Default, PartialEq)]
struct Excludes {
    /// Each weekday, Monday first.
    weekdays: [bool; 7],
    /// Days by their number from 1970-01-01.
    dates: HashSet<i64>,
    /// Days worked whatever else is said.
    included: HashSet<i64>,
}

impl Excludes {
    /// Whether the day `day` (counted from 1970-01-01) is not worked.
    fn excludes(&self, day: i64) -> bool {
        !self.included.contains(&day) && (self.weekdays[weekday(day)] || self.dates.contains(&day))
    }

    /// Whether any day is excluded.
    fn any(&self) -> bool {
        self.weekdays.iter().any(|day| *day) || !self.dates.is_empty()
    }
}

/// What a step between two ticks of the axis is counted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    Second,
    Minute,
    Hour,
    Day,
    Week,
    Month,
    Year,
}

/// So many units between ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Step {
    unit: Unit,
    count: i64,
}

/// A Gantt chart, read and placed in time.
#[derive(Debug, Default)]
struct Gantt {
    sections: Vec<String>,
    tasks: Vec<Task>,
    /// How the axis's labels are written, if the text says.
    axis: Option<String>,
    /// The step between ticks, if the text says.
    tick: Option<Step>,
    excludes: Excludes,
    /// The day a week starts on, Monday as 0.
    week_start: usize,
}

/// What is gathered while the lines are read, before the tasks are placed.
#[derive(Debug, Default)]
struct Reading {
    format: Option<Vec<Token>>,
    inclusive: bool,
    excludes: Vec<(String, usize)>,
    includes: Vec<(String, usize)>,
    weekend_friday: bool,
    written: Vec<Written>,
}

/// Reads a Gantt chart.
pub(crate) fn parse(source: &mut Source, title: &mut String) -> Box<dyn Chart> {
    Box::new(read(source, title))
}

/// Reads a Gantt chart, as itself: every line first, then the tasks placed in time, so that
/// the date format and the excluded days may be written anywhere.
fn read(source: &mut Source, title: &mut String) -> Gantt {
    let mut chart = Gantt::default();
    let mut reading = Reading::default();
    let lines = std::mem::take(&mut source.lines);
    for line in &lines {
        if let Err(problem) = statement(line.text, line.number, &mut chart, &mut reading, title) {
            source.problem(line.number, problem);
        }
    }
    let format = reading.format.take().unwrap_or_else(|| tokens("YYYY-MM-DD"));
    excludes(&mut chart, &reading, &format, source);
    place(&mut chart, &reading, &format, source);
    chart
}

/// One line of the chart.
fn statement(
    line: &str,
    number: usize,
    chart: &mut Gantt,
    reading: &mut Reading,
    title: &mut String,
) -> Result<(), String> {
    let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let rest = rest.trim();
    match word {
        "title" => *title = text::label(rest),
        "dateFormat" => reading.format = Some(tokens(rest)),
        "axisFormat" => chart.axis = Some(rest.to_owned()).filter(|format| !format.is_empty()),
        "tickInterval" => {
            chart.tick = Some(step(rest).ok_or_else(|| format!("{} is no tick interval", text::clip(rest)))?);
        }
        "excludes" => reading.excludes.extend(words(rest).map(|word| (word, number))),
        "includes" => reading.includes.extend(words(rest).map(|word| (word, number))),
        "weekday" => {
            chart.week_start = day_named(rest).ok_or_else(|| format!("{} is no day of the week", text::clip(rest)))?;
        }
        "weekend" => match rest.to_ascii_lowercase().as_str() {
            "friday" => reading.weekend_friday = true,
            "saturday" => reading.weekend_friday = false,
            _ => return Err(format!("a weekend starts on friday or saturday, not {}", text::clip(rest))),
        },
        "inclusiveEndDates" => reading.inclusive = true,
        // Nothing here reads the clock, the axis is always on top, every task has a row of its
        // own, and a diagram starts nothing.
        "todayMarker" | "topAxis" | "displayMode" | "click" | "call" => {}
        "section" => {
            if chart.sections.len() >= SECTIONS {
                return Err(format!("only the first {SECTIONS} sections are drawn"));
            }
            chart.sections.push(text::label(rest));
        }
        _ => {
            if reading.written.len() >= MOST {
                return Err(format!("only the first {MOST} tasks are drawn"));
            }
            let written = task(line, number, chart.sections.len().checked_sub(1))?;
            reading.written.push(written);
        }
    }
    Ok(())
}

/// The words of a list, split at blanks and commas.
fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split([',', ' ', '\t']).filter(|word| !word.is_empty()).map(str::to_owned)
}

/// A task as written: `Name :tags, id, start, end`.
fn task(line: &str, number: usize, section: Option<usize>) -> Result<Written, String> {
    let (name, data) = line.split_once(':').ok_or_else(|| format!("did not understand \"{}\"", text::clip(line)))?;
    let name = text::label(name);
    if name.is_empty() {
        return Err("a task needs a name".to_owned());
    }
    let mut parts: Vec<&str> = data.split(',').map(str::trim).collect();
    let mut tags = Tags::default();
    while let Some(first) = parts.first() {
        match *first {
            "done" => tags.done = true,
            "active" => tags.active = true,
            "crit" => tags.crit = true,
            "milestone" => tags.milestone = true,
            "vert" => tags.vert = true,
            _ => break,
        }
        parts.remove(0);
    }
    parts.retain(|part| !part.is_empty());
    let (id, start, end) = match parts[..] {
        [] => return Err(format!("{} needs a length or an end", text::clip(&name))),
        [end] => (None, "", end),
        // Two: a start and an end, or (forgiven) an id and a length after the task before.
        [first, end] if !first.starts_with("after ") && !first.starts_with(|c: char| c.is_ascii_digit()) => {
            (Some(first), "", end)
        }
        [start, end] => (None, start, end),
        [id, start, end] => (Some(id), start, end),
        _ => return Err(format!("{} has more than an id, a start and an end", text::clip(&name))),
    };
    Ok(Written {
        name,
        section,
        tags,
        id: id.map(str::to_owned),
        start: start.to_owned(),
        end: end.to_owned(),
        line: number,
    })
}

/// Reads the excluded and included days.
fn excludes(chart: &mut Gantt, reading: &Reading, format: &[Token], source: &mut Source) {
    let weekend = if reading.weekend_friday { [4, 5] } else { [5, 6] };
    for (word, line) in &reading.excludes {
        let lower = word.to_ascii_lowercase();
        if lower == "weekends" || lower == "weekend" {
            for day in weekend {
                chart.excludes.weekdays[day] = true;
            }
        } else if let Some(day) = day_named(&lower) {
            chart.excludes.weekdays[day] = true;
        } else {
            match date(format, word) {
                Ok(at) => _ = chart.excludes.dates.insert(at.div_euclid(DAY)),
                Err(problem) => source.problem(*line, problem),
            }
        }
    }
    if chart.excludes.weekdays.iter().all(|day| *day) {
        source.problem(reading.excludes.first().map_or(1, |(_, line)| *line), "every day is excluded, so none is");
        chart.excludes.weekdays = [false; 7];
    }
    for (word, line) in &reading.includes {
        match date(format, word) {
            Ok(at) => _ = chart.excludes.included.insert(at.div_euclid(DAY)),
            Err(problem) => source.problem(*line, problem),
        }
    }
}

/// How a task stands while the tasks are placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Placing {
    Waiting,
    Placed(Moment, Moment),
    Failed,
}

/// A task's start and end, read with the date format.
#[derive(Debug, Clone)]
struct Planned {
    start: Start,
    end: End,
}

/// Places every task in time: a task waits for the tasks it follows, however they are ordered
/// in the text. Tasks that wait on each other in a ring are said and left out.
fn place(chart: &mut Gantt, reading: &Reading, format: &[Token], source: &mut Source) {
    // The first task with an id is the one it names.
    let ids: HashMap<&str, usize> = reading
        .written
        .iter()
        .enumerate()
        .rev()
        .filter_map(|(index, task)| task.id.as_deref().map(|id| (id, index)))
        .collect();
    let mut plans: Vec<Option<Planned>> = Vec::with_capacity(reading.written.len());
    for task in &reading.written {
        match planned(task, format, reading.inclusive, &ids) {
            Ok(plan) => plans.push(Some(plan)),
            Err(problem) => {
                source.problem(task.line, problem);
                plans.push(None);
            }
        }
    }
    let mut states: Vec<Placing> =
        plans.iter().map(|plan| if plan.is_some() { Placing::Waiting } else { Placing::Failed }).collect();
    let mut why: Vec<Option<String>> = vec![None; plans.len()];
    // Each round places or fails at least one task, or stops.
    for _ in 0..=2 * plans.len() {
        let mut moved = false;
        for index in 0..plans.len() {
            let Some(plan) = &plans[index] else { continue };
            if states[index] != Placing::Waiting {
                continue;
            }
            match resolve(index, plan, &states, &ids, &chart.excludes) {
                Resolved::Waiting => {}
                Resolved::Placed(start, end) => {
                    states[index] = Placing::Placed(start, end);
                    moved = true;
                }
                Resolved::Failed(problem) => {
                    states[index] = Placing::Failed;
                    why[index] = Some(problem);
                    moved = true;
                }
            }
        }
        if !moved {
            // Whatever still waits waits on a ring: its first task is given up, and the rest go on.
            let Some(stuck) = states.iter().position(|state| *state == Placing::Waiting) else { break };
            states[stuck] = Placing::Failed;
            why[stuck] = Some(format!("{} waits on itself", text::clip(&reading.written[stuck].name)));
        }
    }
    for (index, (task, state)) in reading.written.iter().zip(&states).enumerate() {
        match state {
            Placing::Placed(start, end) => chart.tasks.push(Task {
                name: task.name.clone(),
                section: task.section,
                tags: task.tags,
                start: *start,
                end: *end,
            }),
            Placing::Waiting => source.problem(task.line, format!("{} could not be placed", text::clip(&task.name))),
            Placing::Failed => {
                if let Some(problem) = why[index].take() {
                    source.problem(task.line, problem);
                }
            }
        }
    }
}

/// What came of trying to place a task.
enum Resolved {
    Waiting,
    Placed(Moment, Moment),
    Failed(String),
}

/// Reads a task's start and end with the date format.
fn planned(task: &Written, format: &[Token], inclusive: bool, ids: &HashMap<&str, usize>) -> Result<Planned, String> {
    let known = |list: &str| -> Result<Vec<String>, String> {
        let names: Vec<String> = list.split_whitespace().map(str::to_owned).collect();
        if names.is_empty() {
            return Err(format!("{} names no task to follow", text::clip(&task.name)));
        }
        if let Some(unknown) = names.iter().find(|name| !ids.contains_key(name.as_str())) {
            return Err(format!("no task has the id {}", text::clip(unknown)));
        }
        Ok(names)
    };
    let start = if task.start.is_empty() {
        Start::Previous
    } else if let Some(list) = task.start.strip_prefix("after ") {
        Start::After(known(list)?)
    } else {
        Start::At(date(format, &task.start)?)
    };
    let end = if let Some(list) = task.end.strip_prefix("until ") {
        End::Until(known(list)?)
    } else if let Some(length) = length(&task.end)? {
        End::Lasting(length)
    } else {
        let at = date(format, &task.end)?;
        End::At(if inclusive { at + DAY } else { at })
    };
    Ok(Planned { start, end })
}

/// Tries to place the task at `index`, with what is placed so far.
fn resolve(index: usize, plan: &Planned, states: &[Placing], ids: &HashMap<&str, usize>, off: &Excludes) -> Resolved {
    let of = |name: &String| ids.get(name.as_str()).map(|at| states[*at]);
    let start = match &plan.start {
        Start::At(at) => *at,
        Start::Previous => match states[..index].iter().rev().find(|state| **state != Placing::Failed) {
            None => return Resolved::Failed("the first task needs a start date".to_owned()),
            Some(Placing::Placed(_, end)) => *end,
            Some(_) => return Resolved::Waiting,
        },
        Start::After(names) => {
            let mut latest = None::<Moment>;
            for name in names {
                match of(name) {
                    Some(Placing::Placed(_, end)) => latest = Some(latest.map_or(end, |at| at.max(end))),
                    Some(Placing::Waiting) => return Resolved::Waiting,
                    _ => return Resolved::Failed(format!("it follows {}, which is not drawn", text::clip(name))),
                }
            }
            let Some(latest) = latest else { return Resolved::Failed("it follows nothing".to_owned()) };
            latest
        }
    };
    // A task that follows another starts on the next day worked, not on a day off.
    let start = if matches!(plan.start, Start::At(_)) { start } else { next_worked(start, off) };
    let end = match &plan.end {
        End::At(at) => *at,
        End::Lasting(length) => match worked(start, *length, off) {
            Some(end) => end,
            None => return Resolved::Failed(format!("it ends past {}", YEARS.1)),
        },
        End::Until(names) => {
            let mut earliest = None::<Moment>;
            for name in names {
                match of(name) {
                    Some(Placing::Placed(begins, _)) => earliest = Some(earliest.map_or(begins, |at| at.min(begins))),
                    Some(Placing::Waiting) => return Resolved::Waiting,
                    _ => return Resolved::Failed(format!("it lasts until {}, which is not drawn", text::clip(name))),
                }
            }
            let Some(earliest) = earliest else { return Resolved::Failed("it lasts until nothing".to_owned()) };
            earliest
        }
    };
    if end < start {
        return Resolved::Failed("it ends before it starts".to_owned());
    }
    if end - start > LONGEST * DAY {
        return Resolved::Failed(format!("it lasts more than {LONGEST} days"));
    }
    if !in_years(start) || !in_years(end) {
        return Resolved::Failed(format!("it falls outside the years {} to {}", YEARS.0, YEARS.1));
    }
    Resolved::Placed(start, end)
}

/// Where a task that starts at `start` and lasts `length` of working time ends: each excluded
/// day on the way pushes it a day on. As in Mermaid, the way starts the day after `start`: the
/// day a task starts on counts as worked. `None` when that is past every date drawn.
fn worked(start: Moment, length: Length, off: &Excludes) -> Option<Moment> {
    let mut end = add(start, length)?;
    if off.any() {
        let mut day = start + DAY;
        let mut walked = 0;
        while day < end && walked < 4 * LONGEST {
            if off.excludes(day.div_euclid(DAY)) {
                end += DAY;
            }
            day += DAY;
            walked += 1;
        }
    }
    in_years(end).then_some(end)
}

/// `at`, or where the next day worked starts if `at` falls on a day off.
fn next_worked(at: Moment, off: &Excludes) -> Moment {
    let mut moved = at;
    for _ in 0..14 {
        if !off.excludes(moved.div_euclid(DAY)) {
            return moved;
        }
        moved = (moved.div_euclid(DAY) + 1) * DAY;
    }
    at
}

/// Whether a moment falls in the years a chart may show.
fn in_years(at: Moment) -> bool {
    let (year, _, _) = civil(at.div_euclid(DAY));
    (YEARS.0..=YEARS.1).contains(&year)
}

// ---- The calendar.

/// Days from 1970-01-01 to the date `year`-`month`-`day` (on the Gregorian calendar, also
/// before it was used).
fn days(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let month = i64::from(month);
    // Days into a year counted from the 1st of March, so that a leap day comes last.
    let of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + i64::from(day) - 1;
    let into_era = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    era * 146_097 + into_era - 719_468
}

/// The date of the day `days` after 1970-01-01: its year, month and day.
fn civil(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let into_era = shifted - era * 146_097;
    let year_of_era = (into_era - into_era / 1460 + into_era / 36_524 - into_era / 146_096) / 365;
    let of_year = into_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let march_month = (5 * of_year + 2) / 153;
    let day = (of_year - (153 * march_month + 2) / 5 + 1) as u32;
    let month = if march_month < 10 { march_month + 3 } else { march_month - 9 } as u32;
    (year_of_era + era * 400 + i64::from(month <= 2), month, day)
}

/// The day of the week of the day `days` after 1970-01-01, Monday as 0.
fn weekday(days: i64) -> usize {
    // 1970-01-01 was a Thursday.
    (days + 3).rem_euclid(7) as usize
}

/// Whether `year` has a 29th of February.
fn leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// How many days `month` of `year` has.
fn month_days(year: i64, month: u32) -> u32 {
    match month {
        2 if leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// `at` moved on by `length`: on the calendar for months, the day kept where the month has it
/// (the 31st of January and a month is the last of February). `None` when it leaves the years.
fn add(at: Moment, length: Length) -> Option<Moment> {
    let moved = match length {
        Length::Seconds(seconds) => at.checked_add(seconds)?,
        Length::Months(months) => {
            let (day_number, time) = (at.div_euclid(DAY), at.rem_euclid(DAY));
            let (year, month, day) = civil(day_number);
            let index = year.checked_mul(12)?.checked_add(i64::from(month) - 1)?.checked_add(months)?;
            let (year, month) = (index.div_euclid(12), (index.rem_euclid(12) + 1) as u32);
            days(year, month, day.min(month_days(year, month))) * DAY + time
        }
    };
    in_years(moved).then_some(moved)
}

/// The weekday a name says (`monday`, `mon`), Monday as 0.
fn day_named(name: &str) -> Option<usize> {
    let name = name.trim().to_ascii_lowercase();
    if name.len() < 3 {
        return None;
    }
    WEEKDAYS.iter().position(|day| day.to_ascii_lowercase().starts_with(name.as_str()))
}

/// The months' names.
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
/// The days' names, Monday first.
const WEEKDAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

// ---- Dates as written.

/// A piece of a date format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    Year,
    ShortYear,
    Month,
    MonthName,
    Day,
    Hour,
    Minute,
    Second,
    Millis,
    Meridiem,
    /// Seconds since 1970.
    Unix,
    /// Milliseconds since 1970.
    UnixMillis,
    Literal(char),
}

/// The pieces of a date format such as `YYYY-MM-DD HH:mm`.
fn tokens(format: &str) -> Vec<Token> {
    const NAMED: [(&str, Token); 22] = [
        ("YYYY", Token::Year),
        ("MMMM", Token::MonthName),
        ("MMM", Token::MonthName),
        ("SSS", Token::Millis),
        ("YY", Token::ShortYear),
        ("MM", Token::Month),
        ("DD", Token::Day),
        ("Do", Token::Day),
        ("HH", Token::Hour),
        ("hh", Token::Hour),
        ("mm", Token::Minute),
        ("ss", Token::Second),
        ("M", Token::Month),
        ("D", Token::Day),
        ("H", Token::Hour),
        ("h", Token::Hour),
        ("m", Token::Minute),
        ("s", Token::Second),
        ("A", Token::Meridiem),
        ("a", Token::Meridiem),
        ("X", Token::Unix),
        ("x", Token::UnixMillis),
    ];
    let mut out = Vec::new();
    let mut rest = format.trim();
    'outer: while let Some(c) = rest.chars().next() {
        if out.len() > 64 {
            break;
        }
        for (name, token) in NAMED {
            if let Some(after) = rest.strip_prefix(name) {
                out.push(token);
                rest = after;
                continue 'outer;
            }
        }
        out.push(Token::Literal(c));
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// The parts of a date as they are read.
#[derive(Debug, Default)]
struct Parts {
    year: Option<i64>,
    month: Option<u32>,
    day: Option<u32>,
    hour: u32,
    minute: u32,
    second: u32,
    afternoon: Option<bool>,
    unix: Option<i64>,
}

/// The moment `text` names, written as `format` says, or else as `YYYY-MM-DD` with or without
/// a time after it.
fn date(format: &[Token], text: &str) -> Result<Moment, String> {
    let text = text.trim();
    let parts = written(format, text)
        .or_else(|| {
            ["YYYY-MM-DD", "YYYY-MM-DD HH:mm", "YYYY-MM-DD HH:mm:ss", "YYYY-MM-DDTHH:mm", "YYYY-MM-DDTHH:mm:ss"]
                .iter()
                .find_map(|fallback| written(&tokens(fallback), text))
        })
        .ok_or_else(|| format!("{} is no date", text::clip(text)))?;
    let moment = if let Some(unix) = parts.unix {
        unix
    } else {
        let year = parts.year.unwrap_or(1970);
        let (month, day) = (parts.month.unwrap_or(1), parts.day.unwrap_or(1));
        let mut hour = parts.hour;
        match parts.afternoon {
            Some(true) if hour < 12 => hour += 12,
            Some(false) if hour == 12 => hour = 0,
            _ => {}
        }
        if !(YEARS.0..=YEARS.1).contains(&year) {
            return Err(format!("{} is outside the years {} to {}", text::clip(text), YEARS.0, YEARS.1));
        }
        if !(1..=12).contains(&month) || day == 0 || day > month_days(year, month) {
            return Err(format!("{} is no day of the calendar", text::clip(text)));
        }
        if hour > 24 || parts.minute > 59 || parts.second > 59 {
            return Err(format!("{} is no time of day", text::clip(text)));
        }
        days(year, month, day) * DAY
            + i64::from(hour) * HOUR
            + i64::from(parts.minute) * MINUTE
            + i64::from(parts.second)
    };
    if in_years(moment) {
        Ok(moment)
    } else {
        Err(format!("{} is outside the years {} to {}", text::clip(text), YEARS.0, YEARS.1))
    }
}

/// Takes up to `most` digits from the front of `rest`, as a number.
fn digits(rest: &mut &str, most: usize) -> Option<i64> {
    let count = rest.bytes().take(most).take_while(u8::is_ascii_digit).count();
    if count == 0 {
        return None;
    }
    let value = rest[..count].parse().ok()?;
    *rest = &rest[count..];
    Some(value)
}

/// The parts of `text` read with `format`, if all of it is written so.
fn written(format: &[Token], text: &str) -> Option<Parts> {
    let mut parts = Parts::default();
    let mut rest = text;
    let small = |rest: &mut &str| digits(rest, 2).and_then(|value| u32::try_from(value).ok());
    for token in format {
        match *token {
            Token::Year => parts.year = Some(digits(&mut rest, 4)?),
            Token::ShortYear => {
                let short = digits(&mut rest, 2)?;
                parts.year = Some(if short > 68 { 1900 + short } else { 2000 + short });
            }
            Token::Month => parts.month = Some(small(&mut rest)?),
            Token::Day => {
                parts.day = Some(small(&mut rest)?);
                // `Do`: an ordinal's ending.
                if let Some(after) = ["st", "nd", "rd", "th"].iter().find_map(|ending| rest.strip_prefix(ending)) {
                    rest = after;
                }
            }
            Token::Hour => parts.hour = small(&mut rest)?,
            Token::Minute => parts.minute = small(&mut rest)?,
            Token::Second => parts.second = small(&mut rest)?,
            Token::Millis => _ = digits(&mut rest, 3)?,
            Token::Meridiem => {
                let lower = rest.get(..2)?.to_ascii_lowercase();
                parts.afternoon = Some(match lower.as_str() {
                    "am" => false,
                    "pm" => true,
                    _ => return None,
                });
                rest = &rest[2..];
            }
            Token::MonthName => {
                let lower = rest.to_ascii_lowercase();
                let found = MONTHS.iter().position(|month| lower.starts_with(&month[..3].to_ascii_lowercase()))?;
                let full = MONTHS[found].to_ascii_lowercase();
                rest = &rest[if lower.starts_with(&full) { full.len() } else { 3 }..];
                parts.month = Some(found as u32 + 1);
            }
            Token::Unix | Token::UnixMillis => {
                let negative = rest.starts_with('-');
                if negative {
                    rest = &rest[1..];
                }
                let whole = digits(&mut rest, 15)?;
                // A part of a second is dropped.
                if let Some(after) = rest.strip_prefix('.') {
                    rest = after.trim_start_matches(|c: char| c.is_ascii_digit());
                }
                let seconds = if *token == Token::UnixMillis { whole / 1000 } else { whole };
                parts.unix = Some(if negative { -seconds } else { seconds });
            }
            Token::Literal(c) if c.is_whitespace() => {
                let trimmed = rest.trim_start();
                if trimmed.len() == rest.len() {
                    return None;
                }
                rest = trimmed;
            }
            Token::Literal(c) => rest = rest.strip_prefix(c)?,
        }
    }
    rest.is_empty().then_some(parts)
}

/// A length such as `3d`, `1.5h`, `2w` or `1M`: `None` when the text is not written as one, a
/// problem when it is one but too long.
fn length(text: &str) -> Result<Option<Length>, String> {
    let text = text.trim();
    let split = text.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let Some(number) = number.parse::<f64>().ok().filter(|number| number.is_finite() && *number >= 0.0) else {
        return Ok(None);
    };
    let seconds = match unit {
        "ms" => 0.001,
        "s" => 1.0,
        "m" => 60.0,
        "h" => 3_600.0,
        "d" => 86_400.0,
        "w" => 604_800.0,
        "M" | "y" => {
            let months = if unit == "y" { number * 12.0 } else { number };
            if months > LONGEST as f64 / 28.0 {
                return Err(format!("{} is longer than {LONGEST} days", text::clip(text)));
            }
            return Ok(Some(Length::Months(months.round() as i64)));
        }
        _ => return Ok(None),
    };
    let total = number * seconds;
    if total > (LONGEST * DAY) as f64 {
        return Err(format!("{} is longer than {LONGEST} days", text::clip(text)));
    }
    Ok(Some(Length::Seconds(total.round() as i64)))
}

/// A tick interval such as `1day` or `2week`.
fn step(text: &str) -> Option<Step> {
    let split = text.find(|c: char| !c.is_ascii_digit())?;
    let count = text[..split].parse::<i64>().ok().filter(|count| (1..=1000).contains(count))?;
    let unit = match &text[split..] {
        "millisecond" | "second" => Unit::Second,
        "minute" => Unit::Minute,
        "hour" => Unit::Hour,
        "day" => Unit::Day,
        "week" => Unit::Week,
        "month" => Unit::Month,
        "year" => Unit::Year,
        _ => return None,
    };
    Some(Step { unit, count })
}

// ---- The axis.

impl Step {
    /// About how long the step is, in seconds: a month at its shortest.
    fn seconds(self) -> i64 {
        self.count
            * match self.unit {
                Unit::Second => 1,
                Unit::Minute => MINUTE,
                Unit::Hour => HOUR,
                Unit::Day => DAY,
                Unit::Week => 7 * DAY,
                Unit::Month => 28 * DAY,
                Unit::Year => 365 * DAY,
            }
    }

    /// The last whole step of the clock or the calendar at or before `from`: weeks start on
    /// `week_start` (Monday as 0), months on their first.
    fn floor(self, from: Moment, week_start: usize) -> Moment {
        let day = from.div_euclid(DAY);
        let (year, month, _) = civil(day);
        match self.unit {
            Unit::Second | Unit::Minute | Unit::Hour => {
                let size = self.seconds();
                day * DAY + (from - day * DAY).div_euclid(size) * size
            }
            Unit::Day => day * DAY,
            Unit::Week => (day - ((weekday(day) + 7 - week_start) % 7) as i64) * DAY,
            Unit::Month => {
                let index = year * 12 + i64::from(month) - 1;
                let index = index - index.rem_euclid(self.count);
                days(index.div_euclid(12), (index.rem_euclid(12) + 1) as u32, 1) * DAY
            }
            Unit::Year => days(year - year.rem_euclid(self.count), 1, 1) * DAY,
        }
    }

    /// The first tick at or after `from`.
    fn first(self, from: Moment, week_start: usize) -> Moment {
        let mut tick = self.floor(from, week_start);
        for _ in 0..4 {
            if tick >= from {
                break;
            }
            tick = self.next(tick);
        }
        tick
    }

    /// The tick after `at`.
    fn next(self, at: Moment) -> Moment {
        let months = match self.unit {
            Unit::Month => self.count,
            Unit::Year => 12 * self.count,
            _ => return at + self.seconds(),
        };
        add(at, Length::Months(months)).unwrap_or(at + self.seconds())
    }
}

/// The steps the axis may take, finest first.
const STEPS: [(Unit, i64); 28] = [
    (Unit::Second, 1),
    (Unit::Second, 5),
    (Unit::Second, 15),
    (Unit::Second, 30),
    (Unit::Minute, 1),
    (Unit::Minute, 5),
    (Unit::Minute, 10),
    (Unit::Minute, 15),
    (Unit::Minute, 30),
    (Unit::Hour, 1),
    (Unit::Hour, 2),
    (Unit::Hour, 3),
    (Unit::Hour, 6),
    (Unit::Hour, 12),
    (Unit::Day, 1),
    (Unit::Day, 2),
    (Unit::Week, 1),
    (Unit::Week, 2),
    (Unit::Month, 1),
    (Unit::Month, 2),
    (Unit::Month, 3),
    (Unit::Month, 6),
    (Unit::Year, 1),
    (Unit::Year, 2),
    (Unit::Year, 5),
    (Unit::Year, 10),
    (Unit::Year, 25),
    (Unit::Year, 50),
];

/// `at` written as `format` says, with strftime's `%` tokens.
fn strftime(at: Moment, format: &str) -> String {
    let day_number = at.div_euclid(DAY);
    let (year, month, day) = civil(day_number);
    let time = at.rem_euclid(DAY);
    let (hour, minute, second) = (time / HOUR, time % HOUR / MINUTE, time % MINUTE);
    let month_name = MONTHS[(month as usize).clamp(1, 12) - 1];
    let day_name = WEEKDAYS[weekday(day_number)];
    let mut out = String::new();
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        if out.len() > 80 {
            break;
        }
        if c != '%' {
            out.push(c);
            continue;
        }
        let mut code = chars.next();
        // `%-d` drops the padding; `%_d` and `%0d` pad as the token does anyway.
        let bare = code == Some('-');
        if matches!(code, Some('-' | '_' | '0')) {
            code = chars.next();
        }
        let two = |value: i64| if bare { value.to_string() } else { format!("{value:02}") };
        match code {
            Some('Y') => out.push_str(&year.to_string()),
            Some('y') => out.push_str(&two(year.rem_euclid(100))),
            Some('m') => out.push_str(&two(i64::from(month))),
            Some('d') => out.push_str(&two(i64::from(day))),
            Some('e') if bare => out.push_str(&day.to_string()),
            Some('e') => {
                if day < 10 {
                    out.push(' ');
                }
                out.push_str(&day.to_string());
            }
            Some('b' | 'h') => out.push_str(&month_name[..3]),
            Some('B') => out.push_str(month_name),
            Some('a') => out.push_str(&day_name[..3]),
            Some('A') => out.push_str(day_name),
            Some('H') => out.push_str(&two(hour)),
            Some('I') => out.push_str(&two(if hour % 12 == 0 { 12 } else { hour % 12 })),
            Some('M') => out.push_str(&two(minute)),
            Some('S') => out.push_str(&two(second)),
            Some('L') => out.push_str("000"),
            Some('p') => out.push_str(if hour < 12 { "AM" } else { "PM" }),
            Some('j') => {
                let of_year = day_number - days(year, 1, 1) + 1;
                let written = if bare { of_year.to_string() } else { format!("{of_year:03}") };
                out.push_str(&written);
            }
            Some('%') | None => out.push('%'),
            Some(other) => {
                out.push('%');
                out.push(other);
            }
        }
    }
    out
}

/// How a tick is labelled when the text does not say: by what changes from tick to tick, the
/// year said where it changes.
fn label(at: Moment, step: Step, first: bool) -> String {
    let time = at.rem_euclid(DAY);
    let (_, month, _) = civil(at.div_euclid(DAY));
    match step.unit {
        Unit::Second => strftime(at, "%H:%M:%S"),
        Unit::Minute | Unit::Hour if time == 0 && !first => strftime(at, "%b %-d"),
        Unit::Minute | Unit::Hour => strftime(at, "%H:%M"),
        Unit::Day | Unit::Week => strftime(at, "%b %-d"),
        Unit::Month if first || month == 1 => strftime(at, "%b %Y"),
        Unit::Month => strftime(at, "%b"),
        Unit::Year => strftime(at, "%Y"),
    }
}

/// The ticks of an axis over `span`, `scale` pixels to a second: the finest step whose labels
/// never touch and stand at least [`SPACING`] apart (from the step the text asks for up, if it
/// asks). The step, and each tick with its label; `None` when no step fits.
fn ticks(
    measure: &dyn Measure,
    span: (Moment, Moment),
    scale: f64,
    asked: Option<Step>,
    format: Option<&str>,
    week_start: usize,
) -> Option<(Step, Vec<(Moment, String)>)> {
    let steps: Vec<Step> = match asked {
        Some(asked) => (0..12).map(|power| Step { count: asked.count.saturating_mul(1 << power), ..asked }).collect(),
        None => STEPS.iter().map(|&(unit, count)| Step { unit, count }).collect(),
    };
    for step in steps {
        let room = step.seconds() as f64 * scale;
        if room < SPACING {
            continue;
        }
        let mut found = Vec::new();
        let mut at = step.first(span.0, week_start);
        while at <= span.1 && found.len() <= TICKS {
            let text = format.map_or_else(|| label(at, step, found.is_empty()), |format| strftime(at, format));
            found.push((at, text));
            let next = step.next(at);
            if next <= at {
                break;
            }
            at = next;
        }
        if found.len() > TICKS {
            continue;
        }
        let widest = found.iter().map(|(_, text)| measure.text(text, Font::SMALL, None).0).fold(0.0_f32, f32::max);
        if room >= f64::from(widest + TICK_PAD.0 + TICK_PAD.1) {
            return Some((step, found));
        }
    }
    None
}

/// `text` broken into lines no wider than `width` where it can be, at blanks: for words that
/// stand left-aligned, which a wrap would centre.
fn broken(measure: &dyn Measure, text: &str, font: Font, width: f32) -> String {
    let mut out = String::new();
    for (index, paragraph) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let mut line = String::new();
        for word in paragraph.split(' ').filter(|word| !word.is_empty()) {
            let tried = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
            if !line.is_empty() && measure.text(&tried, font, None).0 > width {
                out.push_str(&line);
                out.push('\n');
                word.clone_into(&mut line);
            } else {
                line = tried;
            }
        }
        out.push_str(&line);
    }
    out
}

/// A row of the chart, top to bottom.
#[derive(Debug)]
enum Row<'a> {
    Caption(&'a str),
    Task(&'a Task),
}

impl Chart for Gantt {
    fn layout(&self, measure: &dyn Measure, width: f32) -> Scene {
        let mut scene = Scene::default();
        if self.tasks.is_empty() {
            return scene;
        }
        let shown: Vec<&Task> = self.tasks.iter().filter(|task| !task.tags.vert).collect();
        let width = if width.is_finite() { width.min(WIDEST) } else { 720.0 };

        // The names' column: as wide as the widest name, up to a share of the room.
        let most = (width * 0.36).clamp(120.0, 280.0);
        let widest = shown
            .iter()
            .map(|task| measure.text(&task.name, Font::LABEL, None).0)
            .chain(self.sections.iter().map(|name| measure.text(name, Font::CAPTION, None).0))
            .fold(0.0_f32, f32::max);
        let column = widest.min(most).ceil();
        let left = column + GUTTER;
        let chart_width = (width - left).max(NARROWEST).round();
        let right = left + chart_width;

        // Time across: the first start to the last end, a day around a chart of one moment.
        let first = self.tasks.iter().map(|task| task.start).min().unwrap_or(0);
        let last = self.tasks.iter().map(|task| task.end).max().unwrap_or(first);
        let mut span = if last - first < MINUTE { (first - DAY / 2, last + DAY / 2) } else { (first, last) };
        // A milestone at an end keeps its diamond inside the chart.
        let at_end = |end: Moment| {
            let hit = shown.iter().any(|task| task.tags.milestone && task.start + (task.end - task.start) / 2 == end);
            if hit { DIAMOND + 2.0 } else { 0.0 }
        };
        let inset = (at_end(first), at_end(last));
        let room = f64::from(chart_width - inset.0 - inset.1);
        // The chart starts on a tick, so that its start is labelled; a wider span may ask for a
        // longer step, so this is done until it holds.
        let mut axis = None;
        for _ in 0..3 {
            axis =
                ticks(measure, span, room / (span.1 - span.0) as f64, self.tick, self.axis.as_deref(), self.week_start);
            match axis {
                Some((step, _)) if step.floor(span.0, self.week_start) < span.0 => {
                    span.0 = step.floor(span.0, self.week_start);
                }
                _ => break,
            }
        }
        let scale = room / (span.1 - span.0) as f64;
        let x = |at: Moment| left + inset.0 + ((at - span.0) as f64 * scale) as f32;

        // The rows: a caption over each section's tasks.
        let mut rows: Vec<(Row, f32, f32)> = Vec::new();
        let mut y = AXIS;
        let mut current = None;
        let mut section_tops = Vec::new();
        for task in &shown {
            if task.section != current {
                current = task.section;
                if let Some(section) = task.section {
                    if !rows.is_empty() {
                        y += SECTION_GAP;
                        section_tops.push(y - SECTION_GAP * 0.5);
                    }
                    let name = self.sections.get(section).map_or("", String::as_str);
                    rows.push((Row::Caption(name), y, CAPTION_ROW));
                    y += CAPTION_ROW;
                }
            }
            let (_, tall) = measure.text(&broken(measure, &task.name, Font::LABEL, column), Font::LABEL, None);
            let height = ROW.max((tall + 10.0).ceil());
            rows.push((Row::Task(task), y, height));
            y += height;
        }
        let bottom = y.round();

        // Days not worked, as faint bands down the chart.
        let day_width = DAY as f64 * scale;
        if self.excludes.any() && day_width >= 2.0 {
            let mut day = span.0.div_euclid(DAY);
            while day * DAY < span.1 {
                if self.excludes.excludes(day) {
                    let (from, to) = (x((day * DAY).max(span.0)).round(), x(((day + 1) * DAY).min(span.1)).round());
                    if to > from {
                        scene.rect(
                            Rect::new(from, AXIS - 3.0, to - from, bottom - AXIS + 3.0),
                            0.0,
                            Role::Group,
                            Stroke::NONE,
                        );
                    }
                }
                day += 1;
            }
        }

        // The axis: a hairline down from each tick, its label hanging beside the line's top.
        for (at, text) in axis.map(|(_, found)| found).unwrap_or_default() {
            let line_x = x(at).round() + 0.5;
            scene.line(vec![Point::new(line_x, 2.0), Point::new(line_x, bottom)], look::guide());
            let (w, _) = measure.text(&text, Font::SMALL, None);
            if line_x + TICK_PAD.0 + w <= right + 0.5 {
                let at = Point::new(line_x + TICK_PAD.0, 0.0);
                scene.text_at(at, (Align::Start, Align::Start), text, Font::SMALL, Role::Muted, None);
            }
        }
        // The chart's top and bottom edges, and a hairline across names and chart over each
        // section after the first.
        for edge in [AXIS - 4.0, bottom] {
            scene.line(vec![Point::new(left, edge + 0.5), Point::new(right, edge + 0.5)], look::guide());
        }
        for top in section_tops {
            let top = top.round() + 0.5;
            scene.line(vec![Point::new(0.0, top), Point::new(right, top)], look::guide());
        }

        for (row, top, height) in &rows {
            let middle = (top + height * 0.5).round();
            match row {
                Row::Caption(name) => {
                    let at = Point::new(0.0, (top + height - 6.0).round());
                    scene.text_at(at, (Align::Start, Align::End), *name, Font::CAPTION, Role::Faint, None);
                }
                Row::Task(task) => {
                    let ink = if task.tags.done && !task.tags.crit { Role::Muted } else { Role::Ink };
                    let name = broken(measure, &task.name, Font::LABEL, column);
                    scene.text_at(Point::new(0.0, middle), (Align::Start, Align::Middle), name, Font::LABEL, ink, None);
                    if task.tags.milestone {
                        let at = task.start + (task.end - task.start) / 2;
                        let date = if span.1 - span.0 < 2 * DAY {
                            strftime(at, "%H:%M")
                        } else if at.rem_euclid(DAY) == 0 {
                            strftime(at, "%b %-d")
                        } else {
                            strftime(at, "%b %-d, %H:%M")
                        };
                        milestone(&mut scene, measure, (task.tags, &date), Point::new(x(at).round(), middle), right);
                    } else {
                        bar(&mut scene, task.tags, x(task.start), x(task.end), middle);
                    }
                }
            }
        }

        // Moments marked down the whole chart, named under it.
        for task in self.tasks.iter().filter(|task| task.tags.vert) {
            let line_x = x(task.start).round() + 0.5;
            let stroke = Stroke::new(if task.tags.crit { Role::Solid } else { Role::Edge }, 1.25).dashed(Dash::Dashed);
            scene.line(vec![Point::new(line_x, AXIS - 4.0), Point::new(line_x, bottom + 4.0)], stroke);
            let at = Point::new(line_x, bottom + 8.0);
            scene.text_at(at, (Align::Middle, Align::Start), task.name.as_str(), Font::SMALL, Role::Muted, None);
        }
        scene
    }
}

/// The fill and outline of a bar or a diamond, by how its task stands (the module's comment
/// says the ladder).
fn paints(tags: Tags) -> (Paint, Stroke) {
    match (tags.done, tags.crit, tags.active) {
        (true, true, _) => (Paint::Role(Role::Node), Stroke::new(Role::Bad, 1.5)),
        (true, false, _) => (Paint::Role(Role::Node), look::outline()),
        (false, true, _) => (Paint::Role(Role::Bad), Stroke::NONE),
        (false, false, true) => (Paint::Role(Role::Part(0)), Stroke::NONE),
        (false, false, false) => (Paint::Role(Role::Soft(0)), Stroke::NONE),
    }
}

/// A task's bar from `from` to `to`, centred on `middle`.
fn bar(scene: &mut Scene, tags: Tags, from: f32, to: f32, middle: f32) {
    let (fill, stroke) = paints(tags);
    let (from, to) = (from.round(), to.round().max(from.round() + 3.0));
    let top = (middle - BAR.0 * 0.5).round();
    // An outline is drawn on whole pixels when the box is half a pixel in.
    let rect = if stroke.paint.is_none() {
        Rect::new(from, top, to - from, BAR.0)
    } else {
        let inset = stroke.width * 0.5;
        Rect::new(from + inset, top + inset, to - from - 2.0 * inset, BAR.0 - 2.0 * inset)
    };
    scene.rect(rect, BAR.1.min(rect.w * 0.5), fill, stroke);
}

/// A milestone's diamond at `center`, its date beside it: after it, or before it where there
/// is no room after. A milestone not done is a step stronger than a bar, so that it is seen.
fn milestone(scene: &mut Scene, measure: &dyn Measure, (tags, date): (Tags, &str), center: Point, right: f32) {
    let (fill, stroke) = match paints(tags) {
        (Paint::Role(Role::Soft(part)), stroke) => (Paint::Role(Role::Part(part)), stroke),
        other => other,
    };
    let r = DIAMOND;
    let points = vec![
        Point::new(center.x, center.y - r),
        Point::new(center.x + r, center.y),
        Point::new(center.x, center.y + r),
        Point::new(center.x - r, center.y),
    ];
    scene.polygon(points, fill, stroke);
    let (w, _) = measure.text(date, Font::SMALL, None);
    let gap = r + 6.0;
    let (place, align) = if center.x + gap + w <= right {
        (Point::new(center.x + gap, center.y), Align::Start)
    } else {
        (Point::new(center.x - gap, center.y), Align::End)
    };
    scene.text_at(place, (align, Align::Middle), date, Font::SMALL, Role::Muted, None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Item, Roughly};

    fn parsed(text: &str) -> (Gantt, String, Vec<crate::Problem>) {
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

    fn on(year: i64, month: u32, day: u32) -> Moment {
        days(year, month, day) * DAY
    }

    fn span(chart: &Gantt, name: &str) -> (Moment, Moment) {
        let task = chart.tasks.iter().find(|task| task.name == name).unwrap();
        (task.start, task.end)
    }

    #[test]
    fn the_calendar_counts_right() {
        assert_eq!(days(1970, 1, 1), 0);
        assert_eq!(days(2000, 3, 1), 11_017);
        assert_eq!(civil(11_017), (2000, 3, 1));
        assert_eq!(civil(-1), (1969, 12, 31));
        // Every day from 1900 to 2200 comes back as itself, one after the other.
        let mut before = civil(days(1900, 1, 1) - 1);
        for day in days(1900, 1, 1)..days(2201, 1, 1) {
            let (year, month, date) = civil(day);
            assert_eq!(days(year, month, date), day);
            assert!((year, month, date) > before && date <= month_days(year, month));
            before = (year, month, date);
        }
        assert_eq!(weekday(days(2024, 1, 1)), 0, "a Monday");
        assert_eq!(weekday(days(2000, 2, 29)), 1, "a Tuesday");
        assert!(leap(2000) && leap(2024) && !leap(1900) && !leap(2100));
        assert_eq!(month_days(2024, 2), 29);
        assert_eq!(add(on(2024, 1, 31), Length::Months(1)), Some(on(2024, 2, 29)));
        assert_eq!(add(on(2023, 11, 15), Length::Months(3)), Some(on(2024, 2, 15)));
        assert_eq!(add(on(2024, 1, 1), Length::Months(-1)), Some(on(2023, 12, 1)));
        assert_eq!(add(on(2199, 1, 1), Length::Months(36)), None);
        assert_eq!(
            strftime(on(2024, 3, 4) + 9 * HOUR + 5 * MINUTE, "%Y-%m-%d %H:%M %a %b %-d %e %j %I%p %%"),
            "2024-03-04 09:05 Mon Mar 4  4 064 09AM %"
        );
        assert_eq!(day_named("Sun"), Some(6));
        assert_eq!(day_named("mo"), None);
    }

    #[test]
    fn dates_and_lengths_are_read_as_written() {
        let iso = tokens("YYYY-MM-DD");
        assert_eq!(date(&iso, "2024-02-29"), Ok(on(2024, 2, 29)));
        assert_eq!(date(&iso, "2024-01-05 14:30"), Ok(on(2024, 1, 5) + 14 * HOUR + 30 * MINUTE), "a time after it");
        assert!(date(&iso, "2023-02-29").is_err());
        assert!(date(&iso, "9999-01-01").is_err());
        assert!(date(&iso, "1000-01-01").is_err());
        let day_first = tokens("DD/MM/YYYY HH:mm");
        assert_eq!(date(&day_first, "05/03/2024 08:15"), Ok(on(2024, 3, 5) + 8 * HOUR + 15 * MINUTE));
        assert_eq!(date(&tokens("HH:mm"), "10:30"), Ok(10 * HOUR + 30 * MINUTE));
        assert_eq!(date(&tokens("MMM D, YYYY"), "Mar 5, 2024"), Ok(on(2024, 3, 5)));
        assert_eq!(date(&tokens("MMMM Do YYYY"), "March 5th 2024"), Ok(on(2024, 3, 5)));
        assert_eq!(date(&tokens("h:mm A"), "2:05 PM"), Ok(14 * HOUR + 5 * MINUTE));
        assert_eq!(date(&tokens("X"), "86400"), Ok(DAY));
        assert_eq!(date(&tokens("x"), "86400000"), Ok(DAY));
        assert_eq!(date(&tokens("YY-M-D"), "24-3-5"), Ok(on(2024, 3, 5)));
        for bad in ["", "-", "2024", "2024-13-01", "2024-00-10", "2024-01-01 24:61", "é", "2024-01-01x"] {
            assert!(date(&iso, bad).is_err(), "{bad:?}");
        }
        assert_eq!(length("3d"), Ok(Some(Length::Seconds(3 * DAY))));
        assert_eq!(length("1.5h"), Ok(Some(Length::Seconds(5_400))));
        assert_eq!(length("2w"), Ok(Some(Length::Seconds(14 * DAY))));
        assert_eq!(length("30m"), Ok(Some(Length::Seconds(1_800))));
        assert_eq!(length("1M"), Ok(Some(Length::Months(1))));
        assert_eq!(length("1y"), Ok(Some(Length::Months(12))));
        assert_eq!(length("2024-01-01"), Ok(None));
        assert_eq!(length("3x"), Ok(None));
        assert!(length("9000d").is_err() && length("999y").is_err());
        assert_eq!(length("1e30d"), Ok(None));
        assert_eq!(step("1week"), Some(Step { unit: Unit::Week, count: 1 }));
        assert_eq!(step("3month"), Some(Step { unit: Unit::Month, count: 3 }));
        assert_eq!(step("0day"), None);
        assert_eq!(step("week"), None);
    }

    #[test]
    fn every_statement_is_read() {
        let (chart, title, problems) = parsed(
            "gantt\n title Release 2.0\n dateFormat YYYY-MM-DD\n axisFormat %b %d\n tickInterval 1week\n \
             todayMarker off\n section Build\n Design :done, des, 2024-01-01, 2024-01-05\n \
             Build API :active, api, after des, 5d\n Client :crit, client, 2024-01-03, 1w\n \
             section Ship\n Review :crit, done, rev, after api client, 2d\n Launch :milestone, launch, after rev, 0d\n \
             Write notes :3d\n Polish :p1, after des, until launch\n Freeze :vert, 2024-01-10, 0d",
        );
        assert_eq!(problems, []);
        assert_eq!(title, "Release 2.0");
        assert_eq!(chart.sections, ["Build", "Ship"]);
        assert_eq!(chart.axis.as_deref(), Some("%b %d"));
        assert_eq!(chart.tick, Some(Step { unit: Unit::Week, count: 1 }));
        assert_eq!(span(&chart, "Design"), (on(2024, 1, 1), on(2024, 1, 5)));
        assert_eq!(span(&chart, "Build API"), (on(2024, 1, 5), on(2024, 1, 10)));
        assert_eq!(span(&chart, "Client"), (on(2024, 1, 3), on(2024, 1, 10)));
        assert_eq!(span(&chart, "Review"), (on(2024, 1, 10), on(2024, 1, 12)), "after the later of the two");
        assert_eq!(span(&chart, "Launch"), (on(2024, 1, 12), on(2024, 1, 12)));
        assert_eq!(span(&chart, "Write notes"), (on(2024, 1, 12), on(2024, 1, 15)), "after the task before");
        assert_eq!(span(&chart, "Polish"), (on(2024, 1, 5), on(2024, 1, 12)));
        let review = chart.tasks.iter().find(|task| task.name == "Review").unwrap();
        assert!(review.tags.crit && review.tags.done && !review.tags.active);
        assert_eq!(chart.tasks[0].section, Some(0));
        assert_eq!(chart.tasks.iter().find(|task| task.name == "Launch").unwrap().section, Some(1));
        assert!(chart.tasks.iter().any(|task| task.tags.vert && !task.tags.milestone));
    }

    #[test]
    fn a_task_waits_for_what_it_follows_wherever_it_is_written() {
        let (chart, _, problems) = parsed(
            "gantt\n Second :b, after a, 2d\n First :a, 2024-05-01, 3d\n Until :2024-04-20, until a\n Third :c, after b, until d\n \
             Fourth :d, 2024-05-20, 1d",
        );
        assert_eq!(problems, []);
        assert_eq!(span(&chart, "First"), (on(2024, 5, 1), on(2024, 5, 4)));
        assert_eq!(span(&chart, "Second"), (on(2024, 5, 4), on(2024, 5, 6)));
        assert_eq!(span(&chart, "Third"), (on(2024, 5, 6), on(2024, 5, 20)));
        assert_eq!(span(&chart, "Until"), (on(2024, 4, 20), on(2024, 5, 1)));
        // Drawn in the text's order, whatever order they were placed in.
        let names: Vec<&str> = chart.tasks.iter().map(|task| task.name.as_str()).collect();
        assert_eq!(names, ["Second", "First", "Until", "Third", "Fourth"]);
    }

    #[test]
    fn excluded_days_are_skipped_when_a_length_is_counted() {
        let (chart, _, problems) = parsed(
            "gantt\n excludes weekends, 2024-01-10\n Work :2024-01-04, 5d\n Fixed :2024-01-04, 2024-01-09\n \
             Short :2024-01-01, 1d",
        );
        assert_eq!(problems, []);
        // Thursday the 4th and five working days: Thu, Fri, (Sat, Sun), Mon, Tue, (Wed the 10th),
        // Thu. It ends as Friday the 12th starts.
        assert_eq!(span(&chart, "Work"), (on(2024, 1, 4), on(2024, 1, 12)));
        assert_eq!(span(&chart, "Fixed"), (on(2024, 1, 4), on(2024, 1, 9)), "an end date is kept");
        assert_eq!(span(&chart, "Short"), (on(2024, 1, 1), on(2024, 1, 2)));
        assert!(chart.excludes.excludes(days(2024, 1, 6)) && !chart.excludes.excludes(days(2024, 1, 8)));
        let (chart, _, _) = parsed("gantt\n excludes weekends\n A :2024-01-05, 1d\n B :1d\n C :2024-01-06, 1d");
        assert_eq!(span(&chart, "B"), (on(2024, 1, 8), on(2024, 1, 9)), "what follows starts on a day worked");
        // As Mermaid counts it, the day a task starts on is worked whatever it is: a length
        // only looks at the days after it.
        assert_eq!(span(&chart, "C"), (on(2024, 1, 6), on(2024, 1, 7)), "a date written is kept");
        let (chart, _, _) = parsed("gantt\n excludes weekends\n A :a, 2024-01-06, 2d\n B :2024-01-05, 2d");
        assert_eq!(span(&chart, "A"), (on(2024, 1, 6), on(2024, 1, 9)));
        assert_eq!(span(&chart, "B"), (on(2024, 1, 5), on(2024, 1, 9)));
        let (chart, _, problems) =
            parsed("gantt\n weekend friday\n excludes weekends, sunday\n includes 2024-01-05\n A :2024-01-01, 1d");
        assert_eq!(problems, []);
        assert!(chart.excludes.excludes(days(2024, 1, 6)) && chart.excludes.excludes(days(2024, 1, 7)));
        assert!(!chart.excludes.excludes(days(2024, 1, 5)), "included");
        assert!(chart.excludes.excludes(days(2024, 1, 12)), "a friday");
        let (chart, _, problems) = parsed("gantt\n inclusiveEndDates\n A :2024-01-01, 2024-01-03");
        assert_eq!((problems, span(&chart, "A")), (vec![], (on(2024, 1, 1), on(2024, 1, 4))));
    }

    #[test]
    fn what_makes_no_sense_is_said_and_the_rest_drawn() {
        let (chart, _, problems) = parsed(
            "gantt\n Orphan :5d\n A :a, 2024-01-01, 3d\n B :after nobody, 2d\n C :2024-13-40, 2d\n D :x, after y, 1d\n \
             E :y, after x, 1d\n F :2024-02-01, 2024-01-01\n G :2024-01-01, 9000d\n H\n :2d\n I :done\n \
             J :1, 2, 3, 4\n tickInterval 1fortnight\n weekday someday\n K :1850-01-01, 1d\n L :2024-01-01, 3q\n \
             excludes monday tuesday wednesday thursday friday saturday sunday\n M :2d",
        );
        let lines: Vec<usize> = problems.iter().map(|problem| problem.line).collect();
        for line in [2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18] {
            assert!(lines.contains(&line), "line {line} is said: {problems:?}");
        }
        assert!(!lines.contains(&3) && !lines.contains(&19), "{problems:?}");
        let names: Vec<&str> = chart.tasks.iter().map(|task| task.name.as_str()).collect();
        assert_eq!(names, ["A", "M"]);
        assert_eq!(span(&chart, "M"), (on(2024, 1, 4), on(2024, 1, 6)), "after the last task drawn");
    }

    #[test]
    fn hostile_input_never_panics_and_gives_finite_sizes() {
        for odd in [
            "",
            ":",
            "::::",
            "a :",
            "a : after",
            "a : until",
            "a :x, 2024-01-01, 0d\n b :after x x x x, 0d",
            "a :2024-01-01, 1ms",
            "a :2200-12-31, 1d",
            "a :2024-01-01, 4999d",
            "dateFormat\n a :2024-01-01, 1d",
            "dateFormat X\n a :-999999999999999, 1d",
            "dateFormat x\n a :1700000000000, 1h",
            "axisFormat %\n a :2024-01-01, 1d",
            "axisFormat %Q%-\n a :2024-01-01, 900d",
            "tickInterval 1second\n a :2024-01-01, 4000d",
            "tickInterval 1000year\n a :2024-01-01, 4000d",
            "a :milestone, 2024-01-01, 0d",
            "a :vert, 2024-01-01, 0d",
            "excludes weekends\n a :1900-01-01, 4999d",
            "\u{202e}é :2024-01-01, 1d\n section \u{0}",
        ] {
            let (chart, _, _) = parsed(&format!("gantt\n{odd}"));
            for width in [f32::NAN, -5.0, 0.0, 300.0, 1e9] {
                let scene = chart.layout(&Roughly, width);
                if let Some(bounds) = scene.bounds(&Roughly) {
                    assert!(bounds.w.is_finite() && bounds.h.is_finite() && bounds.w < 3000.0, "{odd:?}: {bounds:?}");
                }
            }
        }
        let many = (1..5000).fold(String::from("gantt\n t0 :t0, 2024-01-01, 1d\n"), |text, n| {
            text + &format!("section S{n}\n T{n} :t{n}, after t{}, {}d\n", n - 1, n % 7 + 1)
        });
        let chart = crate::parse(&many).unwrap();
        assert!(!chart.problems.is_empty());
        assert!(chart.layout(&Roughly, 720.0).height.is_finite());
        assert_eq!(crate::parse("gantt").unwrap().layout(&Roughly, 720.0).items.len(), 0);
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
    fn a_chart_fills_its_room_and_nothing_overlaps() {
        let chart = crate::parse(include_str!("../samples/gantt-1-release.mmd")).unwrap();
        assert_eq!(chart.problems, []);
        for width in [400.0, 760.0, 1400.0] {
            let scene = chart.layout(&Roughly, width);
            assert!(scene.width <= WIDEST + 40.0, "{}", scene.width);
            if width > 700.0 {
                assert!(scene.width >= width.min(WIDEST) - 2.0, "it fills the room: {} of {width}", scene.width);
            }
            let all = Rect::new(0.0, 0.0, scene.width, scene.height);
            assert!(all.holds(scene.bounds(&Roughly).unwrap(), 0.01));
            let found = words(&scene);
            for (index, (text, rect)) in found.iter().enumerate() {
                for (other, there) in &found[index + 1..] {
                    assert!(!rect.overlaps(*there), "{text} overlaps {other} at {width}");
                }
            }
            // No words lie on a bar or a band.
            let filled: Vec<Rect> = scene
                .items
                .iter()
                .filter_map(|item| match item {
                    Item::Rect {
                        rect,
                        fill: Paint::Role(Role::Part(_) | Role::Soft(_) | Role::Bad | Role::Node),
                        ..
                    } => Some(*rect),
                    _ => None,
                })
                .collect();
            for (text, rect) in &found {
                assert!(filled.iter().all(|bar| !bar.overlaps(*rect)), "{text} lies on a bar");
            }
        }
    }

    #[test]
    fn ticks_never_touch() {
        let measure = Roughly;
        for (span, chart_width) in [
            ((on(2024, 1, 1), on(2024, 1, 2)), 600.0),
            ((on(2024, 1, 1), on(2024, 3, 1)), 600.0),
            ((on(2024, 1, 1), on(2026, 6, 1)), 400.0),
            ((on(2024, 1, 1), on(2024, 1, 1) + 2 * HOUR), 600.0),
            ((on(1900, 1, 1), on(2200, 1, 1)), 600.0),
        ] {
            let scale = chart_width / (span.1 - span.0) as f64;
            let found = ticks(&measure, span, scale, None, None, 0).map(|(_, found)| found).unwrap_or_default();
            assert!(found.len() >= 2, "{span:?}: {found:?}");
            for pair in found.windows(2) {
                let room = (pair[1].0 - pair[0].0) as f64 * scale;
                let (w, _) = measure.text(&pair[0].1, Font::SMALL, None);
                assert!(room >= f64::from(w + TICK_PAD.0 + TICK_PAD.1) - 0.01, "{pair:?}");
            }
        }
        // Weeks start on the day asked, months on their first.
        let weeks = Some(Step { unit: Unit::Week, count: 1 });
        let found = ticks(&measure, (on(2024, 1, 3), on(2024, 3, 1)), 600.0 / (58.0 * DAY as f64), weeks, None, 0)
            .map(|(_, found)| found)
            .unwrap_or_default();
        assert!(!found.is_empty() && found.iter().all(|(at, _)| weekday(at.div_euclid(DAY)) == 0), "{found:?}");
        assert_eq!(Step { unit: Unit::Month, count: 1 }.first(on(2024, 1, 3), 0), on(2024, 2, 1));
        assert_eq!(Step { unit: Unit::Day, count: 1 }.first(on(2024, 1, 3) + HOUR, 0), on(2024, 1, 4));
        assert_eq!(Step { unit: Unit::Week, count: 1 }.first(on(2024, 1, 3), 6), on(2024, 1, 7), "a Sunday");
    }

    #[test]
    fn the_samples_read_without_a_problem() {
        for text in [
            include_str!("../samples/gantt-1-release.mmd"),
            include_str!("../samples/gantt-2-hours.mmd"),
            include_str!("../samples/gantt-3-weekdays.mmd"),
            include_str!("../samples/gantt-4-tiny.mmd"),
            include_str!("../samples/gantt-5-large.mmd"),
            include_str!("../samples/gantt-6-everything.mmd"),
        ] {
            let chart = crate::parse(text).unwrap();
            assert_eq!(chart.problems, [], "{text}");
            let scene = chart.layout(&Roughly, 728.0);
            let all = Rect::new(0.0, 0.0, scene.width, scene.height);
            assert!(all.holds(scene.bounds(&Roughly).unwrap(), 0.01));
        }
    }
}
