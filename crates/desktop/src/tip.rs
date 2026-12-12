//! Tooltips: what resting the mouse on something shows, over everything.
//! Most are a line of words ([`Tip::text`]). A number that sums something
//! up opens into a card of what it is made of: a title, a figure (a grid
//! of cells, a bar in parts, a ring) and rows that name the figure's
//! parts, each with the mark that stands for it there.

#![expect(clippy::many_single_char_names, reason = "p, t, x, y and w are the drawing code's names everywhere")]

use crate::paint::{Color, Painter, Rect, fade};
use crate::text::TextLayout;
use crate::theme;
use crate::ui::{Ui, icon, id};

/// A tooltip's width.
const WIDTH: f32 = 300.0;
/// The room between its edge and what it says.
const PAD: f32 = 12.0;
/// Height of a row, and of one that is part of the row above it.
const ROW_H: f32 = 22.0;
const INNER_H: f32 = 18.0;
/// How far a row's name is set in behind its mark.
const INDENT: f32 = 16.0;
/// Cells in a line of a grid.
const ACROSS: usize = 20;
/// A ring's size and how thick it is drawn.
const RING: f32 = 80.0;
const RING_THICK: f32 = 10.0;
/// How long a figure takes to draw itself once its tooltip shows, in seconds.
const DRAWN_IN: f32 = 0.45;

/// What a tooltip says: a paragraph, then rows of a name and a value. A
/// card has more: a title over them, a figure between them, a note under them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tip {
    /// What it is of, over everything else; empty for none.
    pub title: String,
    /// What that sums up to, at the title's right; empty for none.
    pub sum: String,
    /// The words, wrapped; empty for none.
    pub text: String,
    /// What it draws of its rows.
    pub figure: Figure,
    /// Rows under them, the value at the right.
    pub rows: Vec<Row>,
    /// A faint line under the rows; empty for none.
    pub note: String,
    /// It opens at the left of what it is of rather than under it, where there is room: what a
    /// panel at the window's edge shows of a row, without covering the rows under it.
    pub beside: bool,
}

/// A row of a [`Tip`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Row {
    /// What it is.
    pub name: String,
    /// How much, at the right.
    pub value: String,
    /// What stands for it in the figure, drawn before its name.
    pub mark: Option<Mark>,
    /// It is part of the row above: set in, smaller and fainter.
    pub inner: bool,
    /// More on it, wrapped under its name; empty for none. A row with more to it leads with its name.
    pub detail: String,
}

impl Row {
    /// A row of a name and a value.
    #[must_use]
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self { name: name.into(), value: value.into(), ..Self::default() }
    }

    /// The same row with `mark` before its name.
    #[must_use]
    pub fn marked(self, mark: Mark) -> Self {
        Self { mark: Some(mark), ..self }
    }

    /// The same row as a part of the one above.
    #[must_use]
    pub fn inner(self) -> Self {
        Self { inner: true, ..self }
    }
}

/// What stands for a part: in a figure, and before the row that names it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mark {
    /// Something held: filled, this strong (`0..=1` of the text's colour).
    Held(f32),
    /// Kept free on purpose: an outline.
    Reserved,
    /// Free: the faint track.
    Free,
    /// An icon; before a row only.
    Icon(char),
}

/// What a [`Tip`] draws between its words and its rows.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Figure {
    /// Nothing.
    #[default]
    None,
    /// A grid of cells, each an equal share of a whole, filled in order: what a context holds.
    Cells(Vec<Mark>),
    /// One bar in parts, each a share (`0..=1`) of the whole.
    Bar(Vec<(f32, Mark)>),
    /// A ring in parts, each a share (`0..=1`) of the whole, with what they come to in its
    /// middle and rows of a name and a value beside it.
    Ring {
        /// The parts, clockwise from the top.
        parts: Vec<(f32, Mark)>,
        /// What stands in the ring's middle.
        middle: String,
        /// The rows at its right.
        beside: Vec<(String, String)>,
    },
}

impl Figure {
    /// How much room it takes, the gap under it included, drawn `inner` wide.
    fn height(&self, inner: f32) -> f32 {
        match self {
            Self::None => 0.0,
            Self::Cells(cells) => cells.len().div_ceil(ACROSS) as f32 * (inner / ACROSS as f32) + 8.0,
            Self::Bar(_) => 20.0,
            Self::Ring { .. } => RING + 12.0,
        }
    }
}

impl Tip {
    /// A tooltip of just `text`.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self { text: text.into(), ..Self::default() }
    }

    /// A card called `title` that sums up to `sum`, opening beside what it is of.
    #[must_use]
    pub fn card(title: impl Into<String>, sum: impl Into<String>) -> Self {
        Self { title: title.into(), sum: sum.into(), beside: true, ..Self::default() }
    }
}

/// The colour of `mark`, as strong as `shown` (`0..=1`).
fn ink(t: &theme::Palette, mark: Mark, shown: f32) -> Color {
    match mark {
        Mark::Held(strength) => fade(t.text, strength.clamp(0.0, 1.0) * shown),
        Mark::Reserved | Mark::Icon(_) => fade(t.text_faint, shown),
        Mark::Free => fade(t.hover, shown),
    }
}

/// Draws `mark` in the square `at`.
fn swatch(p: &mut Painter, at: Rect, mark: Mark, shown: f32) {
    let t = p.theme;
    let radius = (at.w * 0.3).min(3.0);
    match mark {
        Mark::Reserved => p.bordered(at, fade(t.surface, 0.0), radius, 1.0, ink(&t, mark, shown)),
        Mark::Icon(glyph) => {
            icon::draw(p, glyph, (at.x + at.w * 0.5, at.y + at.h * 0.5), 13.0, fade(t.text_muted, shown));
        }
        Mark::Held(_) | Mark::Free => p.rect(at, ink(&t, mark, shown), radius),
    }
}

/// Draws `figure` at `(x, y)`, `w` wide: `shown` is how far the tooltip has faded in, `grown` how
/// much of the figure has drawn itself (both `0..=1`).
fn draw_figure(p: &mut Painter, figure: &Figure, (x, y, w): (f32, f32, f32), (shown, grown): (f32, f32)) {
    let t = p.theme;
    match figure {
        Figure::None => {}
        Figure::Cells(cells) => {
            let pitch = w / ACROSS as f32;
            let size = pitch - 3.0;
            for (index, mark) in cells.iter().enumerate() {
                let at = Rect::new(
                    x + (index % ACROSS) as f32 * pitch + 1.5,
                    y + (index / ACROSS) as f32 * pitch,
                    size,
                    size,
                );
                // It fills from the first cell on: one not reached yet is still free.
                let reached = (grown * cells.len() as f32 - index as f32).clamp(0.0, 1.0);
                if reached < 1.0 || *mark == Mark::Free {
                    swatch(p, at, Mark::Free, shown);
                }
                if *mark != Mark::Free {
                    swatch(p, at, *mark, shown * reached);
                }
            }
        }
        Figure::Bar(parts) => {
            let bar = Rect::new(x, y, w, 8.0);
            p.rect(bar, fade(t.hover, shown), 4.0);
            let mut left = bar.x;
            for (share, mark) in parts {
                let width = (share.clamp(0.0, 1.0) * bar.w * grown).round();
                if width >= 1.0 {
                    p.rect(Rect::new(left, bar.y, (width - 2.0).max(1.0), bar.h), ink(&t, *mark, shown), 3.0);
                }
                left += width;
            }
        }
        Figure::Ring { parts, middle, beside } => {
            let center = (x + RING * 0.5, y + RING * 0.5);
            let ring = (RING * 0.5, RING_THICK);
            p.arc(center, ring, (0.0, 1.0), 0.0, fade(t.hover, shown));
            let mut start = 0.0;
            for (share, mark) in parts {
                let sweep = share.clamp(0.0, 1.0) * grown;
                // A lone part closes the ring: it has no neighbour to part from.
                let gap = if parts.len() > 1 { 1.0 } else { 0.0 };
                p.arc(center, ring, (start, sweep), gap, ink(&t, *mark, shown));
                start += sweep;
            }
            let middle = p.layout(middle, theme::HEADING, None);
            p.text(&middle, center.0 - middle.width() * 0.5, center.1 - middle.height() * 0.5, fade(t.text, shown));
            let (left, right) = (x + RING + 18.0, x + w);
            let mut top = y + (RING - beside.len() as f32 * ROW_H) * 0.5;
            for (name, value) in beside {
                let value = p.layout(value, theme::SMALL, None);
                let mut name = p.layout(name, theme::SMALL, None);
                name.truncate(p.fonts, right - left - value.width() - 10.0);
                p.text(&name, left, top + 2.0, fade(t.text_muted, shown));
                p.text(&value, right - value.width(), top + 2.0, fade(t.text, shown));
                top += ROW_H;
            }
        }
    }
}

/// Draws the tooltip offered this frame, if any, below what it is of (or
/// above it, where there is no room below; or at its left, for one that
/// opens beside), inside `view`. Call last, so it lies over everything.
pub fn draw(p: &mut Painter, ui: &mut Ui, view: Rect) {
    let Some((key, anchor, tip, since)) = ui.take_tip() else { return };
    let t = p.theme;
    let width = WIDTH.min(view.w - 24.0);
    let inner = width - 2.0 * PAD;
    let title_h = if tip.title.is_empty() { 0.0 } else { 28.0 };
    let text = (!tip.text.is_empty()).then(|| p.layout(&tip.text, theme::SMALL, Some(inner)));
    let text_h = text.as_ref().map_or(0.0, TextLayout::height);
    let more = tip.figure != Figure::None || !tip.rows.is_empty() || !tip.note.is_empty();
    let gap = if text.is_some() && more { 8.0 } else { 0.0 };
    let figure_h = tip.figure.height(inner);
    // What a row says under its name, laid out beside its mark.
    let details: Vec<Option<TextLayout>> = tip
        .rows
        .iter()
        .map(|row| {
            let room = inner - if row.mark.is_some() || row.inner { INDENT } else { 0.0 };
            (!row.detail.is_empty()).then(|| p.layout(&row.detail, theme::TINY, Some(room)))
        })
        .collect();
    let height_of = |row: &Row, detail: Option<&TextLayout>| {
        if row.inner { INNER_H } else { ROW_H + detail.map_or(0.0, |detail| detail.height() + 6.0) }
    };
    let rows_h: f32 = tip.rows.iter().zip(&details).map(|(row, detail)| height_of(row, detail.as_ref())).sum();
    let note = (!tip.note.is_empty()).then(|| p.layout(&tip.note, theme::TINY, Some(inner)));
    let note_h = note.as_ref().map_or(0.0, |note| note.height() + 8.0);
    let height = 2.0 * PAD - 2.0 + title_h + text_h + gap + figure_h + rows_h + note_h;

    let left = anchor.x - width - 14.0;
    let (x, y) = if tip.beside && left >= view.x + 12.0 {
        (left, (anchor.y - 6.0).min(view.bottom() - 8.0 - height).max(view.y + 8.0))
    } else {
        let below = anchor.bottom() + 6.0;
        let y = if below + height <= view.bottom() - 8.0 { below } else { (anchor.y - 6.0 - height).max(view.y + 8.0) };
        (anchor.x.min(view.right() - width - 12.0).max(view.x + 12.0), y)
    };
    let card = Rect::new(x, y, width, height);
    let shown = ui.appear(id(("tip", key)));
    // A figure draws itself in, unless the system asks for less motion.
    let drawing = tip.figure != Figure::None && ui.motion().is_some() && since < DRAWN_IN;
    let grown = if drawing {
        ui.animating = true;
        // Eased out: quick at first, settling into place.
        1.0 - (1.0 - since / DRAWN_IN).powi(3)
    } else {
        1.0
    };
    let clip = p.push_clip(view);
    let fill = fade(t.surface, shown);
    let lifted = Rect::new(card.x, card.y + 6.0, card.w, card.h);
    p.shadow_under(lifted, fade(t.shadow, shown), theme::RADIUS, 20.0, (card, theme::RADIUS, fill));
    p.bordered(card, fill, theme::RADIUS, 1.0, fade(t.border_strong, shown));
    let (left, right) = (card.x + PAD, card.right() - PAD);
    let mut top = card.y + PAD - 1.0;
    if !tip.title.is_empty() {
        let sum = p.layout(&tip.sum, theme::SMALL, None);
        p.text(&sum, right - sum.width(), top + 1.0, fade(t.text_muted, shown));
        let mut title = p.layout(&tip.title, theme::LABEL, None);
        title.truncate(p.fonts, inner - sum.width() - 12.0);
        p.text(&title, left, top, fade(t.text, shown));
        top += title_h;
    }
    if let Some(text) = &text {
        p.text(text, left, top, fade(if tip.title.is_empty() { t.text } else { t.text_muted }, shown));
        top += text_h + gap;
    }
    draw_figure(p, &tip.figure, (left, top, inner), (shown, grown));
    top += figure_h;
    for (row, detail) in tip.rows.iter().zip(&details) {
        let style = if row.inner { theme::TINY } else { theme::SMALL };
        let set_in = if row.mark.is_some() || row.inner { INDENT } else { 0.0 };
        if let Some(mark) = row.mark {
            swatch(p, Rect::new(left, top + 6.0, 9.0, 9.0), mark, shown);
        }
        // A row with more to it leads with its name; any other with its value.
        let leads = detail.is_some();
        let (name_ink, value_ink) = match (row.inner, leads) {
            (true, _) => (t.text_faint, t.text_faint),
            (false, true) => (t.text, t.text_faint),
            (false, false) => (t.text_muted, t.text),
        };
        let value = p.layout(&row.value, if leads { theme::TINY } else { style }, None);
        let mut name = p.layout(&row.name, style, None);
        name.truncate(p.fonts, inner - set_in - value.width() - 12.0);
        let line = top + if row.inner { 0.0 } else { 2.0 };
        p.text(&name, left + set_in, line, fade(name_ink, shown));
        p.text(&value, right - value.width(), line + if leads { 1.5 } else { 0.0 }, fade(value_ink, shown));
        if let Some(detail) = detail {
            p.text(detail, left + set_in, top + ROW_H, fade(t.text_muted, shown));
        }
        top += height_of(row, detail.as_ref());
    }
    if let Some(note) = &note {
        p.text(note, left, top + 6.0, fade(t.text_faint, shown));
    }
    p.set_clip(clip);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_is_made_of_a_title_a_figure_and_marked_rows() {
        let tip = Tip::card("Context", "24% full");
        assert!(tip.beside && tip.text.is_empty() && tip.figure == Figure::None);
        assert!(!Tip::text("whole").beside, "a line of words shows under what it is of");
        let row = Row::new("Messages", "24.2k").marked(Mark::Held(1.0));
        assert_eq!((row.mark, row.inner), (Some(Mark::Held(1.0)), false));
        assert!(Row::new("Tool results", "20.1k").inner().inner);
        // A grid takes a line of cells for every twenty, a figure of none takes no room.
        let cells = |count: usize| Figure::Cells(vec![Mark::Free; count]).height(200.0);
        assert!((cells(100) - 58.0).abs() < 1e-3 && (cells(101) - 68.0).abs() < 1e-3);
        assert!(Figure::None.height(200.0).abs() < f32::EPSILON);
    }
}
