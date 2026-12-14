//! User journeys (`journey`): the steps of a journey in order, each scored by how it felt, the
//! scores joined into a path that rises where the journey is happier, gathered in sections.
//!
//! What is read: `title`, `section Name`, and tasks `Task name: score: Actor, Actor`. A score is
//! a number from 1 to 5: one outside that is kept at the nearer end, and said. A task's actors
//! are dots in its column, each actor in a grey of its own, named in a legend.

use std::collections::HashMap;

use crate::look;
use crate::rows::{column_width, fitting, rows};
use crate::scene::{Align, Font, Measure, Point, Rect, Role, Scene, Stroke};
use crate::text;
use crate::{Chart, Source};

/// The most tasks read: more are left out, and said.
const MOST: usize = 200;
/// The most actors told apart: as many as there are greys for parts.
const ACTORS: usize = 8;
/// How wide a task's column is: at least (fewer fit, and the journey goes on over another
/// row), and at most.
const COLUMN: (f32, f32) = (96.0, 200.0);
/// Between two levels of the score.
const LEVEL: f32 = 30.0;
/// The column of the levels' numbers, left of the chart.
const SCALE: f32 = 20.0;
/// The radius of a score's dot, and of the ring of canvas that parts it from the path.
const DOT: (f32, f32) = (10.0, 13.0);
/// An actor's dot: its size, and the room between two.
const ACTOR: (f32, f32) = (8.0, 5.0);
/// Between the chart and the actors' dots under it, and between them and the task's name.
const UNDER: (f32, f32) = (22.0, 10.0);
/// Room either side of a task's name in its column.
const NAME_PAD: f32 = 6.0;
/// Between two rows of the journey, where it goes on over more than one.
const ROW_GAP: f32 = 32.0;
/// The legend: a swatch's size, the room after it, and between two entries.
const LEGEND: (f32, f32, f32) = (8.0, 6.0, 16.0);
/// How the score in a dot is set.
const SCORE: Font = Font { size: 11.0, bold: true, mono: false };

/// A step of the journey.
#[derive(Debug, Clone, PartialEq)]
struct Task {
    name: String,
    /// From 1 to 5.
    score: f32,
    /// Its actors, as indexes into the journey's.
    actors: Vec<usize>,
    section: Option<usize>,
}

/// A journey, read.
#[derive(Debug, Default)]
struct Journey {
    sections: Vec<String>,
    actors: Vec<String>,
    tasks: Vec<Task>,
}

/// Reads a journey.
pub(crate) fn parse(source: &mut Source, title: &mut String) -> Box<dyn Chart> {
    Box::new(read(source, title))
}

/// Reads a journey, as itself.
fn read(source: &mut Source, title: &mut String) -> Journey {
    let mut chart = Journey::default();
    let mut actors: HashMap<String, usize> = HashMap::new();
    let lines = std::mem::take(&mut source.lines);
    for line in &lines {
        if let Err(problem) = statement(line.text, &mut chart, &mut actors, title) {
            source.problem(line.number, problem);
        }
    }
    chart
}

/// One line of the journey.
fn statement(
    line: &str,
    chart: &mut Journey,
    actors: &mut HashMap<String, usize>,
    title: &mut String,
) -> Result<(), String> {
    let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    match word {
        "title" => *title = text::label(rest),
        "section" => {
            if chart.sections.len() >= MOST {
                return Err(format!("only the first {MOST} sections are drawn"));
            }
            chart.sections.push(text::label(rest));
        }
        _ => {
            if chart.tasks.len() >= MOST {
                return Err(format!("only the first {MOST} tasks are drawn"));
            }
            let mut parts = line.splitn(3, ':');
            let name = text::label(parts.next().unwrap_or_default());
            let score = parts.next().ok_or_else(|| format!("did not understand \"{}\"", text::clip(line)))?;
            if name.is_empty() {
                return Err("a task needs a name".to_owned());
            }
            let (score, problem) = scored(score)?;
            let mut named = Vec::new();
            for actor in parts.next().unwrap_or_default().split(',').map(text::label).filter(|actor| !actor.is_empty())
            {
                let next = chart.actors.len();
                let index = *actors.entry(actor.clone()).or_insert(next);
                if index == next {
                    chart.actors.push(actor);
                }
                if !named.contains(&index) {
                    named.push(index);
                }
            }
            let section = chart.sections.len().checked_sub(1);
            chart.tasks.push(Task { name, score, actors: named, section });
            if let Some(problem) = problem {
                return Err(problem);
            }
        }
    }
    Ok(())
}

/// A task's score: from 1 to 5, one outside kept at the nearer end with a word on it.
fn scored(text: &str) -> Result<(f32, Option<String>), String> {
    let text = text.trim();
    let score = text.parse::<f32>().ok().filter(|score| score.is_finite());
    let score = score.ok_or_else(|| format!("{} is no score", text::clip(text)))?;
    if (1.0..=5.0).contains(&score) {
        Ok((score, None))
    } else {
        Ok((score.clamp(1.0, 5.0), Some(format!("a score is from 1 to 5, not {}", text::clip(text)))))
    }
}

/// How the score is written in its dot: a whole number as itself, any other to one place.
fn written(score: f32) -> String {
    if (score - score.round()).abs() < 0.05 { format!("{}", score.round() as i32) } else { format!("{score:.1}") }
}

impl Chart for Journey {
    fn layout(&self, measure: &dyn Measure, width: f32) -> Scene {
        let mut scene = Scene::default();
        if self.tasks.is_empty() {
            return scene;
        }
        let width = if width.is_finite() { width.min(1100.0) } else { 720.0 };
        // Tasks that do not fit across go on over more rows, a section kept on one where it fits.
        let groups: Vec<Option<usize>> = self.tasks.iter().map(|task| task.section).collect();
        let rows = rows(&groups, fitting(width - SCALE, COLUMN.0, 0.0));
        let across = rows.iter().map(ExactSizeIterator::len).max().unwrap_or(1);
        let column = column_width(width - SCALE, across, 0.0, COLUMN);
        let mut top = 0.0_f32;
        // The legend of the actors, over the chart at its right.
        if !self.actors.is_empty() {
            top += legend(&mut scene, measure, &self.actors, SCALE + column * across as f32);
        }
        for range in rows {
            top = self.row(&mut scene, measure, &self.tasks[range], (column, top)) + ROW_GAP;
        }
        scene
    }
}

impl Journey {
    /// One row of the journey, `column` wide for each of its tasks, from `top` down. Returns
    /// where it ends.
    fn row(&self, scene: &mut Scene, measure: &dyn Measure, tasks: &[Task], (column, top): (f32, f32)) -> f32 {
        let left = SCALE;
        let right = left + column * tasks.len() as f32;
        let middle_of = |index: usize| (left + column * (index as f32 + 0.5)).round();
        let mut top = top;
        // The sections over their tasks.
        if self.tasks.iter().any(|task| task.section.is_some()) {
            top += sections(scene, measure, self, tasks, (left, column), top);
        }

        // The levels: a hairline for each, numbered at the left, 5 the highest.
        let chart_top = (top + DOT.1).round();
        let level_y = |score: f32| chart_top + (5.0 - score) * LEVEL;
        for level in 1..=5 {
            let y = level_y(level as f32).round() + 0.5;
            scene.line(vec![Point::new(left, y), Point::new(right, y)], look::guide());
            let at = Point::new(left - 8.0, y);
            scene.text_at(at, (Align::End, Align::Middle), level.to_string(), Font::SMALL, Role::Faint, None);
        }
        // Sections parted by an upright hairline through the levels.
        for (index, pair) in tasks.windows(2).enumerate() {
            if pair[0].section != pair[1].section {
                let x = (left + column * (index + 1) as f32).round() + 0.5;
                scene.line(vec![Point::new(x, level_y(5.0) - 6.0), Point::new(x, level_y(1.0) + 6.0)], look::guide());
            }
        }

        // The path through the scores, eased from one to the next so that it never overshoots.
        let dots: Vec<Point> = tasks
            .iter()
            .enumerate()
            .map(|(index, task)| Point::new(middle_of(index), level_y(task.score).round()))
            .collect();
        let mut chain: Vec<Point> = dots.first().copied().into_iter().collect();
        for pair in dots.windows(2) {
            let half = (pair[1].x - pair[0].x) * 0.5;
            chain.extend([Point::new(pair[0].x + half, pair[0].y), Point::new(pair[1].x - half, pair[1].y), pair[1]]);
        }
        scene.line(Scene::curve(&chain), Stroke::new(Role::Edge, 1.5));
        for (dot, task) in dots.iter().zip(tasks) {
            scene.rect(Rect::around(*dot, (2.0 * DOT.1, 2.0 * DOT.1)), DOT.1, Role::Canvas, Stroke::NONE);
            scene.rect(Rect::around(*dot, (2.0 * DOT.0, 2.0 * DOT.0)), DOT.0, Role::Solid, Stroke::NONE);
            scene.text(*dot, written(task.score), SCORE, Role::OnSolid);
        }

        // Under each column: its actors' dots, then its name.
        let actors_y = (level_y(1.0) + UNDER.0).round();
        let names_y = if self.actors.is_empty() { actors_y } else { actors_y + ACTOR.0 + UNDER.1 };
        let mut bottom = names_y;
        for (index, task) in tasks.iter().enumerate() {
            let middle = middle_of(index);
            let count = task.actors.len() as f32;
            let spread = count * ACTOR.0 + (count - 1.0).max(0.0) * ACTOR.1;
            for (nth, actor) in task.actors.iter().enumerate() {
                let x = (middle - spread * 0.5 + nth as f32 * (ACTOR.0 + ACTOR.1)).round();
                let swatch = Rect::new(x, actors_y, ACTOR.0, ACTOR.0);
                scene.rect(swatch, ACTOR.0 * 0.5, Role::Part((actor % ACTORS) as u8), Stroke::NONE);
            }
            let wrap = column - 2.0 * NAME_PAD;
            let (_, tall) = measure.text(&task.name, Font::LABEL, Some(wrap));
            bottom = bottom.max(names_y + tall);
            let at = Point::new(middle, names_y);
            scene.text_at(at, (Align::Middle, Align::Start), task.name.as_str(), Font::LABEL, Role::Ink, Some(wrap));
        }
        bottom.ceil()
    }
}

/// The legend of the actors, a swatch before each name, in rows that end at `right`. Returns
/// how tall it is, the room under it included.
fn legend(scene: &mut Scene, measure: &dyn Measure, actors: &[String], right: f32) -> f32 {
    let entries: Vec<(&str, f32, f32)> = actors
        .iter()
        .map(|actor| {
            let (w, h) = measure.text(actor, Font::SMALL, None);
            (actor.as_str(), (LEGEND.0 + LEGEND.1 + w).ceil(), h)
        })
        .collect();
    let tall = entries.iter().map(|entry| entry.2).fold(0.0_f32, f32::max).ceil();
    let room = (right - SCALE).max(120.0);
    // Rows of entries that fit across, each set flush to the right.
    let mut rows: Vec<Vec<(usize, f32)>> = vec![Vec::new()];
    let mut across = 0.0;
    for (index, entry) in entries.iter().enumerate() {
        let wanted = if across > 0.0 { across + LEGEND.2 + entry.1 } else { entry.1 };
        if across > 0.0 && wanted > room {
            rows.push(Vec::new());
            across = entry.1;
        } else {
            across = wanted;
        }
        if let Some(row) = rows.last_mut() {
            row.push((index, entry.1));
        }
    }
    for (number, row) in rows.iter().enumerate() {
        let y = number as f32 * (tall + 4.0);
        let used: f32 = row.iter().map(|(_, w)| w).sum::<f32>() + LEGEND.2 * (row.len() - 1) as f32;
        let mut x = (right - used).round();
        for (index, w) in row {
            let (name, _, _) = entries[*index];
            let swatch = Rect::new(x, (y + (tall - LEGEND.0) * 0.5).round(), LEGEND.0, LEGEND.0);
            scene.rect(swatch, LEGEND.0 * 0.5, Role::Part((index % ACTORS) as u8), Stroke::NONE);
            let at = Point::new(x + LEGEND.0 + LEGEND.1, y + tall * 0.5);
            scene.text_at(at, (Align::Start, Align::Middle), name, Font::SMALL, Role::Muted, None);
            x += w + LEGEND.2;
        }
    }
    (rows.len() as f32 * (tall + 4.0) + 12.0).ceil()
}

/// The captions of the sections over `tasks`, each centred over a bracket that spans its
/// tasks. Returns how tall they are, the room under them included.
fn sections(
    scene: &mut Scene,
    measure: &dyn Measure,
    chart: &Journey,
    tasks: &[Task],
    (left, column): (f32, f32),
    top: f32,
) -> f32 {
    let mut runs = Vec::new();
    let mut start = 0;
    while start < tasks.len() {
        let section = tasks[start].section;
        let end = tasks[start..].iter().position(|task| task.section != section).map_or(tasks.len(), |n| start + n);
        if let Some(name) = section.and_then(|section| chart.sections.get(section)) {
            let (from, to) = (left + column * start as f32, left + column * end as f32);
            runs.push((from.round() + 4.0, to.round() - 4.0, name.as_str()));
        }
        start = end;
    }
    (look::sections(scene, measure, &runs, top) + 8.0 - top).ceil()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Item, Roughly};

    fn parsed(text: &str) -> (Journey, String, Vec<crate::Problem>) {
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
    fn every_statement_is_read() {
        let (chart, title, problems) = parsed(
            "journey\n title My working day\n Wake up: 2\n section Go to work\n Make tea: 5: Me\n \
             Go upstairs: 3: Me, Cat\n section Go home\n Sit down: 4.5: Cat, Me, Cat",
        );
        assert_eq!(problems, []);
        assert_eq!(title, "My working day");
        assert_eq!(chart.sections, ["Go to work", "Go home"]);
        assert_eq!(chart.actors, ["Me", "Cat"]);
        let tasks: Vec<(&str, f32, Vec<usize>, Option<usize>)> = chart
            .tasks
            .iter()
            .map(|task| (task.name.as_str(), task.score, task.actors.clone(), task.section))
            .collect();
        assert_eq!(
            tasks,
            [
                ("Wake up", 2.0, vec![], None),
                ("Make tea", 5.0, vec![0], Some(0)),
                ("Go upstairs", 3.0, vec![0, 1], Some(0)),
                ("Sit down", 4.5, vec![1, 0], Some(1)),
            ]
        );
        assert_eq!((written(4.5), written(3.0)), ("4.5".to_owned(), "3".to_owned()));
    }

    #[test]
    fn what_makes_no_sense_is_said_and_the_rest_drawn() {
        let (chart, _, problems) =
            parsed("journey\n Too happy: 9: Me\n Too sad: -3\n Odd: lots\n No score\n : 3: Me\n Fine: 3: Me");
        assert_eq!(problems.iter().map(|problem| problem.line).collect::<Vec<_>>(), [2, 3, 4, 5, 6]);
        let scores: Vec<f32> = chart.tasks.iter().map(|task| task.score).collect();
        assert_eq!(scores, [5.0, 1.0, 3.0], "kept at the nearer end");
        for odd in ["", ":", "::::", "a:NaN", "a:inf", "a:1e40", "section", "\u{202e}é : 3 : \u{0}, ,,", "a: 3: ,"] {
            let (chart, _, _) = parsed(&format!("journey\n{odd}\n{odd}"));
            for width in [f32::NAN, -5.0, 0.0, 300.0, 1e9] {
                let scene = chart.layout(&Roughly, width);
                if let Some(bounds) = scene.bounds(&Roughly) {
                    assert!(bounds.w.is_finite() && bounds.h.is_finite() && bounds.w < 2000.0, "{odd:?}");
                }
            }
        }
        let many =
            (0..5000).fold(String::from("journey\n"), |text, n| text + &format!("T{n}: {}: A{}\n", n % 5 + 1, n % 30));
        let chart = crate::parse(&many).unwrap();
        assert!(!chart.problems.is_empty());
        assert!(chart.layout(&Roughly, 720.0).width.is_finite());
        assert_eq!(crate::parse("journey").unwrap().layout(&Roughly, 720.0).items.len(), 0);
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
    fn happier_is_higher_and_nothing_overlaps() {
        for text in [
            include_str!("../samples/journey-1-signup.mmd"),
            include_str!("../samples/journey-2-tiny.mmd"),
            include_str!("../samples/journey-3-support.mmd"),
            include_str!("../samples/journey-4-onboarding.mmd"),
        ] {
            let chart = crate::parse(text).unwrap();
            assert_eq!(chart.problems, [], "{text}");
            for width in [360.0, 760.0, 1300.0] {
                let scene = chart.layout(&Roughly, width);
                let all = Rect::new(0.0, 0.0, scene.width, scene.height);
                assert!(all.holds(scene.bounds(&Roughly).unwrap(), 0.01));
                let found = words(&scene);
                for (index, (text, rect)) in found.iter().enumerate() {
                    for (other, there) in &found[index + 1..] {
                        assert!(!rect.overlaps(*there), "{text} overlaps {other} at {width}");
                    }
                }
                // No words lie on an actor's grey.
                for item in &scene.items {
                    if let Item::Rect { rect, fill: crate::Paint::Role(Role::Part(_)), .. } = item {
                        assert!(found.iter().all(|(_, words)| !words.overlaps(*rect)));
                    }
                }
            }
        }
        // A happier task's dot stands higher.
        let (chart, _, _) = parsed("journey\n Low: 1\n High: 5");
        let scene = chart.layout(&Roughly, 600.0);
        let dots: Vec<f32> = scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Rect { rect, fill: crate::Paint::Role(Role::Solid), .. } => Some(rect.y),
                _ => None,
            })
            .collect();
        assert!(dots.len() == 2 && dots[1] < dots[0], "{dots:?}");
    }
}
