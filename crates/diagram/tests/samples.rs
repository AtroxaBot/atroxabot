//! Every diagram in `samples/` is read whole and drawn within its own size, and what a hostile
//! diagram costs is bounded.

use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

use atroxabot_diagram::{Item, Point, Rect, Roughly, Scene, parse};

/// The samples, by name: `(file name, text)`.
fn samples() -> Vec<(String, String)> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
    let mut samples: Vec<(String, String)> = std::fs::read_dir(&folder)
        .expect("the samples folder")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|kind| kind == "mmd"))
        .map(|entry| {
            let text = std::fs::read_to_string(entry.path()).expect("a sample is text");
            (entry.file_name().to_string_lossy().into_owned(), text)
        })
        .collect();
    samples.sort();
    samples
}

/// Every point `scene` draws at, with the name of what draws there.
fn points(scene: &Scene) -> Vec<(&'static str, Point)> {
    let mut all = Vec::new();
    for item in &scene.items {
        match item {
            Item::Rect { rect, .. } => {
                all.extend([("a box", Point::new(rect.x, rect.y)), ("a box", Point::new(rect.right(), rect.bottom()))]);
            }
            Item::Polygon { points, .. } => all.extend(points.iter().map(|&point| ("a shape", point))),
            Item::Line { points, .. } => all.extend(points.iter().map(|&point| ("a line", point))),
            Item::Sector { center, radius, .. } => {
                all.extend([
                    ("a slice", Point::new(center.x - radius, center.y - radius)),
                    ("a slice", Point::new(center.x + radius, center.y + radius)),
                ]);
            }
            Item::Text { at, .. } => all.push(("words", *at)),
        }
    }
    all
}

#[test]
fn every_sample_is_read_whole_and_drawn_inside_its_own_size() {
    let samples = samples();
    assert!(samples.len() >= 9, "the samples are there: {}", samples.len());
    for (name, text) in &samples {
        let diagram = parse(text).unwrap_or_else(|| panic!("{name} is a diagram"));
        assert!(diagram.problems.is_empty(), "{name}: {:?}", diagram.problems);
        for width in [320.0, 720.0, 1400.0] {
            let scene = diagram.layout(&Roughly, width);
            assert!(!scene.items.is_empty(), "{name} draws something at {width}");
            assert!(
                scene.width.is_finite() && scene.height.is_finite() && scene.width > 0.0 && scene.height > 0.0,
                "{name}"
            );
            let bounds = scene.bounds(&Roughly).expect("it draws something");
            assert!(
                Rect::new(0.0, 0.0, scene.width, scene.height).holds(bounds, 0.01),
                "{name} at {width}: {bounds:?}"
            );
            for (what, point) in points(&scene) {
                assert!(point.x.is_finite() && point.y.is_finite(), "{name}: {what} at {point:?}");
                // A line's width and a shadow's reach may lie over the edge; a shape's place may not.
                let inside =
                    (-2.0..=scene.width + 2.0).contains(&point.x) && (-2.0..=scene.height + 2.0).contains(&point.y);
                assert!(inside, "{name} at {width}: {what} at {point:?} outside {} x {}", scene.width, scene.height);
            }
        }
    }
}

#[test]
fn a_sample_cut_off_anywhere_still_reads() {
    // What an agent is still writing, or wrote wrong: never a panic, never a size that is no number.
    for (name, text) in samples() {
        let cuts: Vec<usize> = text.char_indices().map(|(at, _)| at).step_by(7).collect();
        for cut in cuts {
            if let Some(diagram) = parse(&text[..cut]) {
                let scene = diagram.layout(&Roughly, 700.0);
                assert!(scene.width.is_finite() && scene.height.is_finite(), "{name} cut at {cut}");
            }
        }
    }
}

#[test]
#[ignore = "a measurement: cargo test --release -p atroxabot-diagram costs -- --ignored --nocapture"]
fn costs() {
    let time = |name: &str, text: &str| {
        let start = Instant::now();
        let diagram = parse(text).expect("a diagram");
        let read = start.elapsed();
        let scene = diagram.layout(&Roughly, 900.0);
        let laid = start.elapsed().saturating_sub(read);
        println!(
            "{name:<34} read {:>8.3} ms, laid out {:>9.3} ms, {:>6} things, {} left out",
            read.as_secs_f64() * 1e3,
            laid.as_secs_f64() * 1e3,
            scene.items.len(),
            diagram.problems.len()
        );
    };
    for (name, text) in samples() {
        time(&name, &text);
    }
    // The worst a reply could ask for: as many nodes and lines as are read, in the costliest shapes.
    // `line` for each number below `count`, under `header`.
    let lines = |header: &str, count: usize, line: &dyn Fn(&mut String, usize)| {
        let mut text = format!("{header}\n");
        (0..count).for_each(|n| line(&mut text, n));
        text
    };
    time(
        "a chain of 600",
        &lines("flowchart TD", 700, &|text, n| {
            let _ = writeln!(text, " n{n} --> n{}", n + 1);
        }),
    );
    time(
        "300 lines across every layer",
        &lines("flowchart TD", 300, &|text, n| {
            let _ = writeln!(text, " n{n} --> n{}\n n0 -->|far| n{}", n + 1, n + 1);
        }),
    );
    time(
        "600 lines between two rows",
        &lines("flowchart LR", 600, &|text, n| {
            let _ = writeln!(text, " a{} --> b{}", n % 24, (n * 7) % 25);
        }),
    );
    time(
        "600 lines among 90 nodes",
        &lines("flowchart TD", 600, &|text, n| {
            let _ = writeln!(text, " n{} --> n{}", (n * 13) % 90, (n * 29 + 7) % 90);
        }),
    );
    // A long chain, and lines that run far back up it: each would pass through every layer between.
    let back = |header: &str, arrow: &str| {
        let mut text = lines(header, 300, &|text, n| {
            let _ = writeln!(text, " n{n} {arrow} n{} : a", n + 1);
        });
        (0..299).for_each(|n| {
            let _ = writeln!(text, " n{} {arrow} n{}", 300 - n % 7, n % 5);
        });
        text
    };
    let mut chain = lines("flowchart TD", 300, &|text, n| {
        let _ = writeln!(text, " n{n} -->|a| n{}", n + 1);
    });
    (0..299).for_each(|n| {
        let _ = writeln!(chain, " n{} --> n{}", 300 - n % 7, n % 5);
    });
    time("300 in a chain, 299 lines back", &chain);
    time("the same of states", &back("stateDiagram-v2", "-->"));
    time("the same of classes", &back("classDiagram", "-->"));
    time(
        "1000 lines with numbers at both ends",
        &lines("classDiagram", 1000, &|text, n| {
            let _ = writeln!(text, " C{} \"1\" --> \"*\" C{} : has", n % 400, (n * 7) % 400);
        }),
    );
    time(
        "30000 & 30000",
        &format!("flowchart TD\n {} --> {}", "A & ".repeat(29_999) + "A", "A & ".repeat(29_999) + "A"),
    );
    time(
        "1990 dashed messages",
        &lines("sequenceDiagram", 1990, &|text, n| {
            let _ = writeln!(text, " p{} -->> p{}: x", n % 100, (n * 37) % 100);
        }),
    );
    let nested = format!("flowchart TD\n{}{}", " subgraph s\n".repeat(200), " A --> B\n");
    time("200 subgraphs inside each other", &nested);
}

/// A label keeps 400 characters and words told over several lines 2400 bytes: whatever word of
/// a sample is made far longer than that, nothing longer is drawn.
#[test]
fn no_word_however_long_is_drawn_whole() {
    let long = "x".repeat(5000);
    let mut worst: Vec<(usize, String)> = Vec::new();
    for (name, text) in samples() {
        let lines: Vec<&str> = text.lines().collect();
        for (number, line) in lines.iter().enumerate().skip(1) {
            let words: Vec<&str> = line.split(' ').collect();
            for word in (0..words.len()).filter(|&word| !words[word].is_empty()).take(5) {
                let mut changed = words.clone();
                changed[word] = &long;
                let mut all = lines.clone();
                let changed = changed.join(" ");
                all[number] = &changed;
                let Some(diagram) = parse(&all.join("\n")) else { continue };
                let scene = diagram.layout(&Roughly, 720.0);
                let longest = scene
                    .items
                    .iter()
                    .filter_map(|item| match item {
                        Item::Text { text, .. } => Some(text.len()),
                        _ => None,
                    })
                    .max()
                    .unwrap_or(0);
                if longest > 2400 {
                    worst.push((longest, format!("{name} line {} word {word}", number + 1)));
                }
            }
        }
    }
    worst.sort();
    worst.dedup_by(|a, b| a.1.split(" line").next() == b.1.split(" line").next());
    assert!(worst.is_empty(), "{} drawn whole: {worst:#?}", worst.len());
}
