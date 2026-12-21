//! What the pages of the settings are made of: rows that belong together, on one sheet without an outline,
//! told apart by a hairline. A row says what it is at its left and holds its control at its right; the sheet
//! is as tall as its rows turn out to be, and grows and shrinks smoothly as rows come and go.
//!
//! Every page is drawn with these and nothing else, so that a switch, a choice and a button look and answer
//! the same everywhere: a switch flips from anywhere on its row, a choice opens a list under its value, and a
//! row with an arrow leads somewhere.

use winit::window::CursorIcon;

use super::Shell;
use super::menu::Menu;
use super::thread::card_ground;
use super::widgets::toggle;
use crate::paint::{Painter, Rect, fade, mix};
use crate::theme;
use crate::ui::{ButtonStyle, Ui, button, icon, icon_button, id};

/// How far what is on a sheet stays from its sides.
pub(super) const PAD: f32 = 16.0;
/// How far in the words of a row begin that has a mark before them.
pub(super) const MARKED: f32 = 54.0;
/// How tall a row is with nothing but its name, and with a line under that.
const LOW: f32 = 46.0;
pub(super) const TALL: f32 = 62.0;
/// How tall a button on a row is.
const BUTTON: f32 = 30.0;
/// The room under a sheet, before what follows it.
pub(super) const UNDER: f32 = 28.0;

/// What a row says: its name, and a line about it (which may be empty).
pub(super) type Words<'a> = (&'a str, &'a str);

/// A sheet being filled, a row at a time.
pub(super) struct Group {
    key: u64,
    x: f32,
    w: f32,
    /// Where it begins, and where the next row goes.
    top: f32,
    y: f32,
    /// Where the drawing was as it began: its ground goes under all since.
    since: usize,
}

impl Group {
    /// Begins the sheet `key` at `(x, y)`, `w` wide.
    pub fn open(p: &Painter, key: &str, (x, y, w): (f32, f32, f32)) -> Self {
        Self { key: id(("group", key)), x, w, top: y, y, since: p.here() }
    }

    /// Room for a row `tall`, with a line over it that begins `inset` from the left unless it is the first.
    pub fn space(&mut self, p: &mut Painter, tall: f32, inset: f32) -> Rect {
        let line = Rect::new(self.x + inset, self.y, self.w - inset - PAD, 1.0);
        if self.y > self.top && seen(p, line) {
            let ink = p.theme.border;
            p.rect(line, ink, 0.0);
        }
        let rect = Rect::new(self.x, self.y, self.w, tall);
        self.y += tall;
        rect
    }

    /// Where the next row goes, were it `tall`.
    pub fn peek(&self, tall: f32) -> Rect {
        Rect::new(self.x, self.y, self.w, tall)
    }

    /// A row's words, `inset` from its left, with `room` left at its right for what it holds.
    fn words(&mut self, p: &mut Painter, (title, detail): Words, inset: f32, room: f32) -> Rect {
        let rect = self.space(p, if detail.is_empty() { LOW } else { TALL }, inset);
        if !seen(p, rect) {
            return rect;
        }
        let (t, width) = (p.theme, rect.w - inset - PAD - room);
        let mut name = p.layout(title, theme::ROW, None);
        name.truncate(p.fonts, width);
        if detail.is_empty() {
            p.text(&name, rect.x + inset, rect.y + (rect.h - name.height()) * 0.5, t.text);
        } else {
            let mut line = p.layout(detail, theme::ROW_NOTE, None);
            line.truncate(p.fonts, width);
            let top = rect.y + (rect.h - name.height() - line.height() - 1.0) * 0.5;
            p.text(&name, rect.x + inset, top, t.text);
            p.text(&line, rect.x + inset, top + name.height() + 1.0, t.text_muted);
        }
        rect
    }

    /// A row with nothing at its right but what the caller puts in the `room` it asks for.
    pub fn row(&mut self, p: &mut Painter, words: Words, room: f32) -> Rect {
        self.words(p, words, PAD, room)
    }

    /// A row with room for a mark before its words. Returns it, and the middle of that mark.
    pub fn marked(&mut self, p: &mut Painter, words: Words, room: f32) -> (Rect, (f32, f32)) {
        let rect = self.words(p, words, MARKED, room);
        (rect, (rect.x + PAD + 13.0, rect.y + rect.h * 0.5))
    }

    /// A row under one with a mark, whose words begin where those do.
    pub fn indented(&mut self, p: &mut Painter, words: Words, room: f32) -> Rect {
        self.words(p, words, MARKED, room)
    }

    /// A row that is one line of quiet words: what stands in a list's place while nothing is on it.
    pub fn quiet(&mut self, p: &mut Painter, text: &str) {
        let rect = self.space(p, LOW, PAD);
        let ink = p.theme.text_muted;
        let mut line = p.layout(text, theme::ROW_NOTE, None);
        line.truncate(p.fonts, rect.w - 2.0 * PAD);
        p.text(&line, rect.x + PAD, rect.y + (rect.h - line.height()) * 0.5, ink);
    }

    /// A row with a switch. Returns whether it was flipped: a click anywhere on the row does.
    pub fn switch(&mut self, p: &mut Painter, ui: &mut Ui, words: Words, on: bool) -> bool {
        let rect = self.words(p, words, PAD, 58.0);
        if !seen(p, rect) {
            return false;
        }
        // The row is what is clicked; the switch shows how it stands.
        let _ = toggle(p, ui, (rect.right() - PAD - 38.0, rect.y + (rect.h - 22.0) * 0.5), on, words.0);
        if ui.hovered(rect) {
            ui.cursor = CursorIcon::Pointer;
        }
        ui.clicked(rect)
    }

    /// A row with a choice of several: the one in use, which opens the list `menu` under it.
    pub fn choice(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        shell: &mut Shell,
        words: Words,
        (label, menu): (&str, Menu),
    ) -> bool {
        const MOST: f32 = 250.0;
        let t = p.theme;
        let mut value = p.layout(label, theme::ROW, None);
        value.truncate(p.fonts, MOST);
        let width = value.width() + 36.0;
        let rect = self.words(p, words, PAD, width + 8.0);
        if !seen(p, rect) {
            return false;
        }
        // Its arrow stands where the switches of the rows around it end.
        let at = Rect::new(rect.right() - PAD - width + 8.0, rect.y + (rect.h - 32.0) * 0.5, width, 32.0);
        let hovered = ui.hovered(at);
        let lit = ui.anim(id(("choice", words.0)), f32::from(u8::from(hovered || shell.menu_open(menu))));
        p.rect(at, fade(t.text, 0.07 * lit), theme::RADIUS_SM);
        let ink = mix(t.text_muted, t.text, lit);
        p.text(&value, at.x + 10.0, at.y + (at.h - value.height()) * 0.5, ink);
        icon::draw(p, icon::CHEVRONS, (at.right() - 14.0, at.y + at.h * 0.5), 14.0, ink);
        if hovered {
            ui.cursor = CursorIcon::Pointer;
        }
        let clicked = ui.clicked(at);
        if clicked {
            shell.toggle_menu(menu, at);
        }
        clicked
    }

    /// A row that ends in a button. Returns whether that was clicked.
    pub fn button(&mut self, p: &mut Painter, ui: &mut Ui, words: Words, (label, style): (&str, ButtonStyle)) -> bool {
        let width = button_width(p, label);
        let rect = self.words(p, words, PAD, width + 12.0);
        seen(p, rect) && button(p, ui, at_right(rect, width, 0.0), label, style, true)
    }

    /// A row that leads somewhere: lit under the mouse, with an arrow and before it `value`. Returns whether
    /// it was clicked. With `mark` there is room for one before its words, whose middle is `mark` after.
    pub fn leads(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        words: Words,
        value: &str,
        mark: Option<&mut (f32, f32)>,
    ) -> bool {
        let t = p.theme;
        let mut says = p.layout(value, theme::ROW_NOTE, None);
        says.truncate(p.fonts, self.w * 0.5);
        let (since, inset) = (p.here(), if mark.is_some() { MARKED } else { PAD });
        let rect = self.words(p, words, inset, says.width() + 36.0);
        if let Some(mark) = mark {
            *mark = (rect.x + PAD + 13.0, rect.y + rect.h * 0.5);
        }
        if !seen(p, rect) {
            return false;
        }
        let hovered = ui.hovered(rect);
        let lit = ui.anim(id(("leads", self.key, (rect.y - self.top) as i32)), f32::from(u8::from(hovered)));
        light(p, since, rect, lit);
        let ink = mix(t.text_muted, t.text, lit);
        p.text(&says, rect.right() - PAD - 22.0 - says.width(), rect.y + (rect.h - says.height()) * 0.5, t.text_muted);
        icon::draw(p, icon::CHEVRON_RIGHT, (rect.right() - PAD - 6.0, rect.y + rect.h * 0.5), 15.0, ink);
        if hovered {
            ui.cursor = CursorIcon::Pointer;
        }
        ui.clicked(rect)
    }

    /// The last row of a list that can grow: what adds to it. `inset` is where the words of its rows begin.
    /// Returns whether it was clicked.
    pub fn add(&mut self, p: &mut Painter, ui: &mut Ui, label: &str, inset: f32) -> bool {
        self.last(p, ui, (icon::PLUS, label), inset)
    }

    /// The last row while something is chosen from the list: what leaves that. Returns whether it was clicked.
    pub fn cancel(&mut self, p: &mut Painter, ui: &mut Ui, inset: f32) -> bool {
        self.last(p, ui, (icon::X, "Cancel"), inset)
    }

    fn last(&mut self, p: &mut Painter, ui: &mut Ui, (glyph, label): (char, &str), inset: f32) -> bool {
        let t = p.theme;
        let rect = self.space(p, LOW, inset);
        if !seen(p, rect) {
            return false;
        }
        let hovered = ui.hovered(rect);
        let lit = ui.anim(id(("add", self.key, label)), f32::from(u8::from(hovered)));
        light(p, p.here(), rect, lit);
        let (ink, mid) = (mix(t.text_muted, t.text, lit), rect.y + rect.h * 0.5);
        let at = if inset > PAD { rect.x + PAD + 13.0 } else { rect.x + PAD + 7.0 };
        icon::draw(p, glyph, (at, mid), 15.0, ink);
        let words = p.layout(label, theme::ROW, None);
        p.text(&words, if inset > PAD { rect.x + inset } else { rect.x + PAD + 24.0 }, mid - words.height() * 0.5, ink);
        if hovered {
            ui.cursor = CursorIcon::Pointer;
        }
        ui.clicked(rect)
    }

    /// Ends the sheet: its ground goes under its rows. Returns where it ends, on its way there while rows
    /// come or go. One without rows is not there.
    pub fn close(self, p: &mut Painter, ui: &mut Ui) -> f32 {
        let tall = self.y - self.top;
        if tall <= 0.0 {
            return self.top;
        }
        let shown = Rect::new(self.x, self.top, self.w, ui.glide(self.key, tall).round());
        if shown.h < tall {
            p.clip_since(self.since, shown);
        }
        let ground = card_ground(&p.theme);
        p.under(self.since, |p| p.rect(shown, ground, theme::CANVAS_RADIUS));
        shown.bottom()
    }
}

/// Whether any of `rect` is on screen: what is scrolled away is given its room and not drawn.
pub(super) fn seen(p: &Painter, rect: Rect) -> bool {
    let clip = p.clip();
    rect.bottom() > clip.y && rect.y < clip.bottom()
}

/// Lights the row `rect` by `lit` under all that was drawn since `since`, a little inside its sheet.
pub(super) fn light(p: &mut Painter, since: usize, rect: Rect, lit: f32) {
    if lit > 0.0 {
        let ink = fade(p.theme.text, 0.05 * lit);
        p.under(since, |p| p.rect(rect.inset(4.0), ink, theme::RADIUS_SM));
    }
}

/// How wide a button is that says `label`.
pub(super) fn button_width(p: &Painter, label: &str) -> f32 {
    p.layout(label, theme::LABEL, None).width() + 28.0
}

/// Where a button `width` wide stands at the end of the row `row`, `before` from what else ends it.
pub(super) fn at_right(row: Rect, width: f32, before: f32) -> Rect {
    Rect::new(row.right() - PAD - before - width, row.y + (row.h - BUTTON) * 0.5, width, BUTTON)
}

/// An icon to press at the end of the row `row`, the `nth` from the right.
pub(super) fn icon_at(p: &mut Painter, ui: &mut Ui, row: Rect, nth: u8, glyph: char) -> (Rect, bool) {
    let x = row.right() - PAD - 28.0 + 7.0 - f32::from(nth) * 32.0;
    let rect = Rect::new(x, row.y + (row.h - 28.0) * 0.5, 28.0, 28.0);
    let clicked = seen(p, row) && icon_button(p, ui, rect, glyph, true);
    (rect, clicked)
}

/// What stands over a sheet: its name and, at its right, something to do with all of it. Returns where the
/// sheet begins, and whether that was clicked.
pub(super) fn caption(
    p: &mut Painter,
    ui: &mut Ui,
    (x, y, w): (f32, f32, f32),
    title: &str,
    act: Option<(&str, bool)>,
) -> (f32, bool) {
    let ink = p.theme.text;
    p.label(title, theme::LABEL, x + 2.0, y, ink);
    let clicked = act.is_some_and(|(label, enabled)| {
        let width = button_width(p, label);
        button(p, ui, Rect::new(x + w - width, y - 5.0, width, 28.0), label, ButtonStyle::Soft, enabled)
    });
    (y + 30.0, clicked)
}

/// A quiet line or two under a sheet. Returns where what follows starts.
pub(super) fn note(p: &mut Painter, (x, y, w): (f32, f32, f32), text: &str) -> f32 {
    let ink = p.theme.text_muted;
    let words = p.layout(text, theme::ROW_NOTE, Some(w - 4.0));
    p.text(&words, x + 2.0, y, ink);
    y + words.height()
}
