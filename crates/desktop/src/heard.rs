//! What the user is saying, as it stands in the text box they say it to: at the caret, the words that will
//! not change any more and, fainter, the ones that still may, with the sound of it at the box's end. An
//! [`Editor`] carries it ([`Editor::heard`]), so every box that draws one shows it, and none has a button or
//! a bar of its own for it. The text itself is the editor's own until the words are written.

use std::borrow::Cow;
use std::collections::VecDeque;

use crate::editor::Editor;
use crate::paint::{Painter, Rect, fade, mix};
use crate::text::{Run, Style, TextLayout};
use crate::ui::Ui;

/// A bar of the sound: how wide it is, and from one to the next.
const BAR_W: f32 = 2.5;
const BAR_STEP: f32 = 5.0;
/// How much of a one-line box the sound takes at its end, with the space before it.
pub const ROOM: f32 = 66.0;
/// How many bars show there, with one on its way in and one on its way out.
pub const BARS: usize = 13;

/// What is being said to a text box, as of this frame.
#[derive(Debug, Clone, Default)]
pub struct Heard {
    /// The words that will not change, with the space that sets them apart from what stands before.
    pub sure: String,
    /// The words that still may.
    pub guess: String,
    /// How loud it was, bar by bar, the newest last.
    pub bars: VecDeque<f32>,
    /// How far the next bar is on its way, `0..=1`.
    pub moving: f32,
    /// The user still speaks. They are done otherwise, and their words are being written.
    pub listening: bool,
    /// What an empty box says meanwhile.
    pub hint: &'static str,
}

impl Editor {
    /// Whether words that are heard stand in it. What is marked is written over by them, as by a key.
    #[must_use]
    pub fn hears_words(&self) -> bool {
        self.heard.as_ref().is_some_and(|heard| !(heard.sure.is_empty() && heard.guess.is_empty()))
    }

    /// The text as it shows: with what is heard at the caret.
    #[must_use]
    pub fn shown(&self) -> Cow<'_, str> {
        let (text, marked) = (self.text(), self.selection());
        match &self.heard {
            Some(Heard { sure, guess, .. }) if self.hears_words() => {
                Cow::Owned([&text[..marked.start], sure, guess, &text[marked.end..]].concat())
            }
            _ => Cow::Borrowed(text),
        }
    }

    /// Where the caret shows in that: after what is heard.
    #[must_use]
    pub fn shown_caret(&self) -> usize {
        match &self.heard {
            Some(heard) if self.hears_words() => self.selection().start + heard.sure.len() + heard.guess.len(),
            _ => self.cursor(),
        }
    }

    /// Lays that text out.
    #[must_use]
    pub fn lay_out(&self, p: &Painter, style: Style, width: Option<f32>) -> TextLayout {
        let shown = self.shown();
        match &self.heard {
            Some(Heard { sure, guess, .. }) if !guess.is_empty() => {
                let from = self.selection().start + sure.len();
                let faint = Run { ink: 1, ..Run::plain(style.font) };
                TextLayout::rich(p.fonts, &shown, &[(from..from + guess.len(), faint)], style, width, p.scale)
            }
            _ => p.layout(&shown, style, width),
        }
    }

    /// Draws `layout`, which [`Editor::lay_out`] made, at `(x, y)`.
    pub fn draw_text(&self, p: &mut Painter, layout: &TextLayout, (x, y): (f32, f32)) {
        let t = p.theme;
        if self.heard.as_ref().is_some_and(|heard| !heard.guess.is_empty()) {
            p.rich(layout, x, y, &[t.text, t.text_faint], t.code_bg);
        } else {
            p.text(layout, x, y, t.text);
        }
    }
}

impl Heard {
    /// Draws the sound at the end of a text box, in `area`.
    pub fn draw(&self, p: &mut Painter, ui: &mut Ui, area: Rect) {
        let moving = if self.listening && !ui.still { self.moving } else { 1.0 };
        draw_sound(p, area, &self.bars, moving, if self.listening { 1.0 } else { 0.35 });
        if self.listening {
            ui.animating |= !ui.still;
        } else if let Some(time) = ui.motion() {
            sweep(p, area, time);
            ui.animating = true;
        }
    }
}

/// Draws how loud it was, the newest at the right end of `area`, the next one `moving` (`0..=1`) on its way
/// in. What lies further back than there is sound is a row of dots.
pub fn draw_sound(p: &mut Painter, area: Rect, bars: &VecDeque<f32>, moving: f32, strength: f32) {
    if area.w < 20.0 {
        return;
    }
    let t = p.theme;
    let clip = p.push_clip(area);
    let (mid, shown) = (area.y + area.h * 0.5, (area.w / BAR_STEP) as usize + 2);
    for back in 0..shown {
        let x = area.right() - BAR_W - (back as f32 + moving - 1.0) * BAR_STEP;
        let level = bars.len().checked_sub(back + 1).map_or(0.0, |at| bars[at]);
        let h = BAR_W + level * (area.h - 6.0 - BAR_W);
        // It comes from the dark at the left.
        let edge = ((x - area.x) / 56.0_f32.min(area.w * 0.4)).clamp(0.0, 1.0);
        let ink = mix(t.text_faint, t.text, (level * 1.6).min(1.0));
        p.rect(Rect::new(x, mid - h * 0.5, BAR_W, h), fade(ink, edge * strength), BAR_W * 0.5);
    }
    p.set_clip(clip);
}

/// A light that goes along `area` again and again.
pub fn sweep(p: &mut Painter, area: Rect, time: f32) {
    let t = p.theme;
    let clip = p.push_clip(area);
    let (mid, shown) = (area.y + area.h * 0.5, (area.w / BAR_STEP) as usize + 1);
    let light = (time * 0.75).fract() * 1.4 - 0.2;
    for at in 0..shown {
        let x = area.x + at as f32 * BAR_STEP;
        let near = 1.0 - (((x - area.x) / area.w - light).abs() / 0.14).min(1.0);
        if near > 0.0 {
            p.rect(Rect::new(x, mid - BAR_W * 0.5, BAR_W, BAR_W), fade(t.text, near * near), BAR_W * 0.5);
        }
    }
    p.set_clip(clip);
}
