//! Notes: a few words in a soft box, beside what they are about and tied to it by a dotted line,
//! or standing by themselves. State and class diagrams have them.

use crate::scene::{Align, Dash, Font, Measure, Point, Rect, Role, Scene, Stroke};

/// Between a node and a note beside it.
pub(crate) const GAP: f32 = 24.0;
/// Between a note's words and its outline: across, and up and down.
pub(crate) const PAD: (f32, f32) = (10.0, 7.0);
/// The width a note's words are wrapped at.
pub(crate) const WRAP: f32 = 200.0;

/// `text` broken into lines no wider than `width` in `font`, at its blanks: for words set
/// flush left, which a renderer's own wrapping would centre. A word longer than that stays whole.
pub(crate) fn wrapped(measure: &dyn Measure, text: &str, font: Font, width: f32) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let mut current = String::new();
        for word in line.split_whitespace() {
            if current.is_empty() {
                current.push_str(word);
                continue;
            }
            let longer = format!("{current} {word}");
            if measure.text(&longer, font, None).0 > width {
                out.push_str(&current);
                out.push('\n');
                word.clone_into(&mut current);
            } else {
                current = longer;
            }
        }
        out.push_str(&current);
    }
    out
}

/// The notes beside a node: before it (on its left, or over it) and after it (on its right, or
/// under it), each with its words broken into lines and its size.
#[derive(Debug, Clone, Default)]
pub(crate) struct Aside {
    notes: [Option<(String, (f32, f32))>; 2],
    /// They stand over and under the node, as the flow goes sideways, not left and right of it.
    stacked: bool,
    /// A note larger than its node starts where the node starts, not around its middle: for a
    /// node that stands at the start of its place, as classes do.
    hanging: bool,
}

impl Aside {
    /// The notes with these words: before the node, and after it.
    pub(crate) fn new(measure: &dyn Measure, words: [&str; 2], stacked: bool) -> Self {
        let note = |words: &str| {
            let words = words.trim();
            (!words.is_empty()).then(|| {
                let lines = wrapped(measure, words, Font::SMALL, WRAP);
                let size = size(measure, &lines);
                (lines, size)
            })
        };
        Self { notes: [note(words[0]), note(words[1])], stacked, hanging: false }
    }

    /// The same notes, each starting where its node starts when it is the larger.
    pub(crate) fn hanging(self) -> Self {
        Self { hanging: true, ..self }
    }

    /// How large the node is with its notes beside it, when it alone is `core`: as much room on
    /// both sides as the larger note takes, so that the node stays in the middle, where the
    /// lines that meet it are led.
    pub(crate) fn around(&self, core: (f32, f32)) -> (f32, f32) {
        let sizes = || self.notes.iter().flatten().map(|(_, size)| *size);
        if self.stacked {
            let room = sizes().map(|size| size.1 + GAP).fold(0.0, f32::max);
            (sizes().map(|size| size.0).fold(core.0, f32::max), core.1 + 2.0 * room)
        } else {
            let room = sizes().map(|size| size.0 + GAP).fold(0.0, f32::max);
            (core.0 + 2.0 * room, sizes().map(|size| size.1).fold(core.1, f32::max))
        }
    }

    /// Where the notes stand beside `core`: each one's box, the two ends of the dotted line that
    /// ties it to the node, and its words.
    fn placed(&self, core: Rect) -> Vec<(Rect, [Point; 2], &str)> {
        let center = core.center();
        let mut placed = Vec::with_capacity(2);
        for (after, note) in self.notes.iter().enumerate() {
            let Some((words, (w, h))) = note else { continue };
            let after = after == 1;
            let (rect, tie) = if self.stacked {
                let y = if after { core.bottom() + GAP } else { core.y - GAP - h };
                let x = if self.hanging && *w > core.w { core.x } else { center.x - w * 0.5 };
                let rect = Rect::new(x.round(), y.round(), *w, *h);
                let x = center.x.round();
                let (from, to) = if after { (core.bottom(), rect.y) } else { (core.y, rect.bottom()) };
                (rect, [Point::new(x, from), Point::new(x, to)])
            } else {
                let x = if after { core.right() + GAP } else { core.x - GAP - w };
                let top = if self.hanging && *h > core.h { core.y } else { center.y - h * 0.5 };
                let rect = Rect::new(x.round(), top.round(), *w, *h);
                let y = center.y.round();
                let (from, to) = if after { (core.right(), rect.x) } else { (core.x, rect.right()) };
                (rect, [Point::new(from, y), Point::new(to, y)])
            };
            placed.push((rect, tie, words.as_str()));
        }
        placed
    }

    /// The boxes of the notes beside `core`.
    pub(crate) fn rects(&self, core: Rect) -> Vec<Rect> {
        self.placed(core).into_iter().map(|(rect, ..)| rect).collect()
    }

    /// Draws the notes beside `core`, each tied to it by a dotted line.
    pub(crate) fn draw(&self, scene: &mut Scene, core: Rect) {
        for (rect, ends, words) in self.placed(core) {
            scene.line(ends.to_vec(), tie());
            draw(scene, rect, words);
        }
    }
}

/// The dotted line that ties a note to what it is about.
pub(crate) fn tie() -> Stroke {
    Stroke::new(Role::Edge, 1.0).dashed(Dash::Dotted)
}

/// How large a note is around its words, already broken into lines.
pub(crate) fn size(measure: &dyn Measure, lines: &str) -> (f32, f32) {
    let (w, h) = measure.text(lines, Font::SMALL, None);
    ((w + 2.0 * PAD.0).ceil(), (h + 2.0 * PAD.1).ceil())
}

/// A note: a soft box with its words, already broken into lines, set flush left in it.
pub(crate) fn draw(scene: &mut Scene, rect: Rect, lines: &str) {
    scene.rect(rect, 5.0, Role::Group, Stroke::new(Role::Grid, 1.0));
    let at = Point::new(rect.x + PAD.0, rect.y + PAD.1);
    scene.text_at(at, (Align::Start, Align::Start), lines, Font::SMALL, Role::Muted, None);
}
