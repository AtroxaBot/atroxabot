//! The pieces the shell's surfaces are built from: smooth scrolling, the
//! modal frame, and the controls of forms (labels, dropdown buttons,
//! switches, option cards and provider tiles).

use winit::window::CursorIcon;

use crate::editor::Editor;
use crate::heard;
use crate::logo::Logo;
use crate::paint::{Color, Painter, Rect, fade, mix};
use crate::text::{Style, TextLayout};
use crate::theme;
use crate::ui::{DRAG_SCROLL, Ui, icon, id, past};

/// How fast a view catches up with where the wheel sent it.
const EASE: f32 = 22.0;

/// A scrolled view: where it is, where it is going, and how far it can go.
///
/// The wheel moves the target, never past the ends known from the last
/// frame, and the position eases after it: nothing is ever drawn beyond the
/// content and snapped back.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Scroll {
    pos: f32,
    target: f32,
    max: f32,
    /// Where its bar was last drawn: over what area, for content how long,
    /// and whether it runs across (else down).
    bar: Option<(Rect, f32, bool)>,
    /// While the bar's thumb is dragged: where along it the mouse holds it.
    grab: Option<f32>,
}

/// How much of a view stays in sight when it moves by a page: about two lines.
const PAGE_KEPT: f32 = 48.0;

/// How wide the strip along a view's edge is that takes hold of its scroll bar.
const ZONE: f32 = 12.0;

/// Where a scroll bar is: the strip that takes the mouse, where its track
/// starts and how long it is, and how long its thumb is.
struct Track {
    zone: Rect,
    start: f32,
    len: f32,
    thumb: f32,
}

impl Track {
    /// The bar of a view over `area` (along its right edge, or its foot when
    /// `across`) for content `content` long.
    fn of(area: Rect, content: f32, across: bool) -> Self {
        // Wide enough for the thickened thumb, narrow enough to stay off the controls rows end in.
        let (zone, start, view) = if across {
            (Rect::new(area.x, area.bottom() - ZONE, area.w, ZONE), area.x + 8.0, area.w)
        } else {
            (Rect::new(area.right() - ZONE, area.y, ZONE, area.h), area.y + 8.0, area.h)
        };
        let len = view - 16.0;
        Self { zone, start, len, thumb: thumb(len, view, content) }
    }
}

impl Scroll {
    /// Takes the wheel (when `hovered`) and a drag of the bar, and returns
    /// the offset to draw at. Call before drawing what scrolls, so a press
    /// on the bar is the bar's alone.
    pub fn update(&mut self, ui: &mut Ui, hovered: bool) -> f32 {
        if self.drag(ui) {
            // The view goes where the mouse takes it, at once.
            self.pos = self.target;
            return self.pos.round();
        }
        if hovered && ui.scroll != 0.0 {
            self.target = (self.target + ui.scroll).clamp(0.0, self.max);
        }
        let gap = self.target - self.pos;
        if gap.abs() < 0.5 {
            self.pos = self.target;
        } else {
            self.pos += gap * (1.0 - (-ui.dt * EASE).exp());
            ui.animating = true;
        }
        self.pos.round()
    }

    /// Tells it how tall the content turned out to be in a view `view` tall.
    pub fn finish(&mut self, ui: &mut Ui, content: f32, view: f32) {
        self.max = (content - view).max(0.0);
        if self.target > self.max {
            self.target = self.max;
        }
        if self.pos > self.max {
            // Content shrank under the view: draw again where it ends.
            self.pos = self.max;
            ui.animating = true;
        }
    }

    /// A press on the bar takes hold of its thumb (one beside the thumb
    /// brings the thumb's middle there first), and moving the mouse moves
    /// the view until the button is let go. Returns whether it is held.
    fn drag(&mut self, ui: &mut Ui) -> bool {
        let Some((area, content, across)) = self.bar else { return false };
        let track = Track::of(area, content, across);
        let along = |ui: &Ui| if across { ui.mouse.0 } else { ui.mouse.1 };
        if self.grab.is_none() && ui.pressed && self.max > 0.0 && ui.hovered(track.zone) {
            let at = track.start + (track.len - track.thumb) * self.progress().unwrap_or(0.0);
            let on = along(ui) - at;
            self.grab = Some(if (0.0..=track.thumb).contains(&on) { on } else { track.thumb * 0.5 });
        }
        let Some(grab) = self.grab else { return false };
        if !ui.down {
            self.grab = None;
            return false;
        }
        ui.held = true;
        let free = track.len - track.thumb;
        if free > 0.0 {
            let progress = ((along(ui) - grab - track.start) / free).clamp(0.0, 1.0);
            self.target = progress * self.max;
        }
        true
    }

    /// Whether its bar is being dragged.
    pub fn dragging(&self) -> bool {
        self.grab.is_some()
    }

    /// Whether the view is headed for its end.
    pub fn at_end(&self) -> bool {
        self.target >= self.max - 1.0
    }

    /// Moves where the view is headed by `by`, never past its ends.
    pub fn nudge(&mut self, by: f32) {
        self.target = (self.target + by).clamp(0.0, self.max);
    }

    /// Moves where the view is headed by `pages` of what it shows (up when below zero), a little
    /// less than a whole one so the last lines read stay in sight. Nothing before it was drawn.
    pub fn page(&mut self, pages: f32) {
        let Some((area, _, across)) = self.bar else { return };
        let view = if across { area.w } else { area.h };
        self.nudge(pages * (view - PAGE_KEPT).max(view * 0.5));
    }

    /// Heads for its end (`end`) or its start.
    pub fn head_for(&mut self, end: bool) {
        self.target = if end { self.max } else { 0.0 };
    }

    /// Moves the view and where it is headed by `by` at once: what lies above it grew by that
    /// much, and what is looked at stays where it is. Call before [`Scroll::finish`].
    pub fn shift(&mut self, by: f32) {
        self.pos = (self.pos + by).max(0.0);
        self.target = (self.target + by).max(0.0);
    }

    /// Where the view is, in content coordinates.
    #[cfg(test)]
    pub fn position(&self) -> f32 {
        self.pos
    }

    /// Sends the view to its end, as far as is known.
    pub fn follow_end(&mut self) {
        self.target = self.max;
    }

    /// Puts the view at its end at once, without easing there.
    pub fn jump_to_end(&mut self) {
        (self.pos, self.target) = (self.max, self.max);
    }

    /// Whether there is anything to scroll, and how far along the view is (`0..=1`).
    pub fn progress(&self) -> Option<f32> {
        (self.max > 0.0).then(|| (self.pos / self.max).clamp(0.0, 1.0))
    }

    /// Heads for where the rows from `top` to `bottom` (in content
    /// coordinates) are inside a view `view` tall.
    pub fn reveal(&mut self, top: f32, bottom: f32, view: f32) {
        // Not `clamp`, which panics when the rows are taller than the view: their top then wins.
        self.target = self.target.max((bottom - view).max(0.0)).min(top.max(0.0));
    }

    /// Puts the view where it is headed at once, without easing there.
    pub fn settle(&mut self) {
        self.pos = self.target;
    }

    /// Back to the top, at once.
    pub fn reset(&mut self) {
        (self.pos, self.target) = (0.0, 0.0);
    }

    /// A thin bar at the right edge of `area` showing where the view is,
    /// over content `content` tall. It thickens under the mouse, and its
    /// thumb can be dragged.
    pub fn bar(&mut self, p: &mut Painter, ui: &mut Ui, area: Rect, content: f32) {
        self.draw_bar(p, ui, area, content, false);
    }

    /// The same along the foot of `area`, for a view that scrolls across
    /// content `content` wide.
    pub fn bar_across(&mut self, p: &mut Painter, ui: &mut Ui, area: Rect, content: f32) {
        self.draw_bar(p, ui, area, content, true);
    }

    fn draw_bar(&mut self, p: &mut Painter, ui: &mut Ui, area: Rect, content: f32, across: bool) {
        self.bar = Some((area, content, across));
        let Some(progress) = self.progress() else { return };
        let track = Track::of(area, content, across);
        let near = self.dragging() || ui.hovered(track.zone);
        let lit = ui.anim(id(("scroll-bar", area.x as i32, area.y as i32, across)), f32::from(u8::from(near)));
        let at = track.start + (track.len - track.thumb) * progress;
        // Its outer edge stays put; it grows inwards.
        let thick = 3.0 + 3.0 * lit;
        let thumb = if across {
            Rect::new(at, area.bottom() - 4.0 - thick, track.thumb, thick)
        } else {
            Rect::new(area.right() - 4.0 - thick, at, thick, track.thumb)
        };
        p.rect(thumb, fade(p.theme.text_faint, 0.35 + 0.4 * lit), thick * 0.5);
    }
}

/// How long a scroll bar's thumb is on a `track`, for a view `view` long
/// over `content`: 28 at least where the track has that, and nothing where a
/// window too small leaves the view no room (`clamp` would panic there).
pub(super) fn thumb(track: f32, view: f32, content: f32) -> f32 {
    (track * view / content.max(1.0)).max(28.0).min(track.max(0.0))
}

/// Dims `view` and draws a centred card of at most `size` over it: a modal.
/// Returns the card and whether a click landed outside it.
pub(super) fn modal(p: &mut Painter, ui: &mut Ui, view: Rect, size: (f32, f32), key: &str) -> (Rect, bool) {
    let t = p.theme;
    let appear = ui.appear(id(("modal", key)));
    p.rect(view, fade(t.scrim, appear), 0.0);
    let (w, h) = (size.0.min(view.w - 48.0), size.1.min(view.h - 64.0));
    let card = Rect::new(
        (view.x + (view.w - w) * 0.5).round(),
        (view.y + (view.h - h) * 0.5 + 10.0 * (1.0 - appear)).round(),
        w,
        h,
    );
    let lifted = Rect::new(card.x, card.y + 16.0, card.w, card.h);
    p.shadow_under(lifted, fade(t.shadow, appear), theme::RADIUS_LG, 48.0, (card, theme::RADIUS_LG, t.bg));
    p.bordered(card, t.bg, theme::RADIUS_LG, 1.0, t.border_strong);
    let outside = ui.released && !card.contains(ui.mouse) && !card.contains(ui.press_pos);
    (card, outside)
}

/// One line of editable text in `rect`: the `placeholder` while it is
/// empty, a caret while `focused`. Text longer than the box slides so the
/// caret stays in view. A press in it places the caret (with Shift, or
/// dragged on, it marks text; twice, a word); giving it the keyboard is
/// the caller's.
pub(super) fn line_field(
    p: &mut Painter,
    ui: &mut Ui,
    rect: Rect,
    editor: &mut Editor,
    (placeholder, style): (&str, Style),
    focused: bool,
) {
    let t = p.theme;
    let mid = rect.y + rect.h * 0.5;
    // While the user speaks to it, the sound takes its end, and its caret is where the words go.
    let hears = editor.heard.is_some();
    let whole = rect;
    let rect = Rect::new(rect.x, rect.y, rect.w - if hears { heard::ROOM } else { 0.0 }, rect.h);
    if editor.shown().is_empty() {
        let placeholder = editor.heard.as_ref().map_or(placeholder, |heard| heard.hint);
        let hint = p.layout(placeholder, style, None);
        let clip = p.push_clip(rect);
        p.text(&hint, rect.x, mid - hint.height() * 0.5, t.text_faint);
        p.set_clip(clip);
    }
    let layout = editor.lay_out(p, style, None);
    // Room for the caret after the last letter; the text is as wide as its end, blanks there too.
    let (shown, width) = (rect.w - 2.0, layout.caret(editor.shown().len()).0.max(layout.width()));
    let marking =
        !hears && !ui.pressed && ui.down && ui.clicks < 2 && rect.contains(ui.press_pos) && ui.mouse != ui.press_pos;
    // Held past either end of the box, the text slides on under the mouse.
    let beyond = past(ui.mouse.0, rect.x, rect.x + shown);
    if marking && beyond != 0.0 {
        editor.slide_by(beyond * ui.dt * DRAG_SCROLL, width, shown);
        ui.animating = true;
    }
    // Where the mouse is in the text as it was last drawn: at the box's edge when it is past it.
    let under = layout.hit(ui.mouse.0.clamp(rect.x, rect.x + shown) - rect.x + editor.slide(), 0.0);
    if ui.pressed && ui.hovered(rect) && !hears {
        editor.set_cursor(under, ui.mods.shift_key());
        if ui.clicks == 2 {
            editor.select_word();
        }
        ui.last_edit = ui.time;
    } else if marking {
        editor.set_cursor(under, true);
    }
    let caret = layout.caret(editor.shown_caret()).0;
    let slide = editor.slide_to(caret, width, shown);
    let clip = p.push_clip(rect);
    let x = rect.x - slide;
    let selection = editor.selection();
    if focused && !selection.is_empty() && !editor.hears_words() {
        let (from, to) = (layout.caret(selection.start).0, layout.caret(selection.end).0);
        p.rect(Rect::new(x + from, mid - 9.0, to - from, 18.0), t.selection, 2.0);
    }
    editor.draw_text(p, &layout, (x, mid - layout.height() * 0.5));
    if focused && ui.caret_visible() {
        p.rect(Rect::new(x + caret, mid - 8.0, 1.5, 16.0), t.mark, 0.0);
    }
    p.set_clip(clip);
    if let Some(heard) = &editor.heard {
        let w = heard::ROOM - 10.0;
        heard.draw(p, ui, Rect::new(whole.right() - w, mid - 13.0, w, 26.0));
    }
}

/// The heading of a section, or of a control.
pub(super) fn field_label(p: &mut Painter, text: &str, x: f32, y: f32) {
    let ink = p.theme.text;
    p.label(text, theme::LABEL, x, y - 1.0, ink);
}

/// The ground of a card over the message box on which something is asked: lifted off the page, lit from
/// above, with no colour to it.
pub(super) fn asking(p: &mut Painter, card: Rect) {
    let t = p.theme;
    let under = Rect::new(card.x + 8.0, card.y + 8.0, card.w - 16.0, card.h);
    p.shadow(under, fade(t.shadow, 0.7), theme::RADIUS_LG, 22.0);
    p.raised(card, t.surface, theme::RADIUS_LG, (mix(t.border_strong, t.border_focus, 0.6), t.border_strong));
}

/// Has what was drawn since `since` ([`Painter::here`]) come up into its place, the first time `key` is drawn.
pub(super) fn come_up(p: &mut Painter, ui: &mut Ui, since: usize, key: u64) {
    let there = ui.arrive(key);
    p.slide_since(since, 14.0 * (1.0 - there));
    p.fade_since(since, there);
}

/// A bar in the place of `words` at `(x, y)`, which would be drawn in `color`: in streamer mode, a name that
/// shows once the mouse is on it.
pub(super) fn veiled(p: &mut Painter, words: &TextLayout, (x, y): (f32, f32), color: Color) {
    let h = (words.height() * 0.42).round();
    p.rect(Rect::new(x, y + ((words.height() - h) * 0.5).round(), words.width(), h), fade(color, 0.22), h * 0.5);
}

/// A button that shows a choice and opens a list: `label` with an optional
/// icon before it and a chevron after. Returns whether it was clicked.
pub(super) fn dropdown(p: &mut Painter, ui: &mut Ui, rect: Rect, glyph: Option<char>, label: &str, open: bool) -> bool {
    let clicked = dropdown_frame(p, ui, rect, label, open, glyph.is_some());
    if let Some(glyph) = glyph {
        icon::draw(p, glyph, (rect.x + 19.0, rect.y + rect.h * 0.5), 15.0, p.theme.text_muted);
    }
    clicked
}

/// A [`dropdown`] without its icon: with `room`, space is left before the
/// label for a mark the caller draws there.
pub(super) fn dropdown_frame(p: &mut Painter, ui: &mut Ui, rect: Rect, label: &str, open: bool, room: bool) -> bool {
    let t = p.theme;
    let hovered = ui.hovered(rect);
    let hover = ui.anim(id(("dropdown", rect.x.to_bits(), rect.y.to_bits())), f32::from(u8::from(hovered || open)));
    p.bordered(
        rect,
        mix(t.bg, t.hover, hover * 0.6),
        theme::RADIUS_SM,
        1.0,
        mix(t.border_strong, t.border_focus, hover),
    );
    let mid = rect.y + rect.h * 0.5;
    let x = rect.x + if room { 36.0 } else { 12.0 };
    let mut text = p.layout(label, theme::BODY, None);
    text.truncate(p.fonts, rect.right() - 30.0 - x);
    p.text(&text, x, mid - text.height() * 0.5, t.text);
    icon::draw(p, icon::CHEVRON_DOWN, (rect.right() - 17.0, mid), 14.0, t.text_faint);
    if hovered {
        ui.cursor = CursorIcon::Pointer;
    }
    ui.clicked(rect)
}

/// A switch, `on` or off, in a 38 by 22 box at `(x, y)`. Returns whether it was clicked.
pub(super) fn toggle(p: &mut Painter, ui: &mut Ui, (x, y): (f32, f32), on: bool, key: &str) -> bool {
    let t = p.theme;
    let rect = Rect::new(x, y, 38.0, 22.0);
    let slide = ui.spring(id(("toggle", key)), f32::from(u8::from(on)));
    p.rect(rect, mix(t.border_strong, t.accent, slide), 11.0);
    let knob = Rect::new(x + 3.0 + 16.0 * slide, y + 3.0, 16.0, 16.0);
    p.rect(knob, mix(t.text_muted, t.on_accent, slide), 8.0);
    if ui.hovered(rect) {
        ui.cursor = CursorIcon::Pointer;
    }
    ui.clicked(rect)
}

/// A square of colour with an icon in it: what a row is about, at a glance.
pub(super) fn badge(p: &mut Painter, rect: Rect, glyph: char, tint: Option<Color>) {
    let t = p.theme;
    let fill = tint.map_or(t.surface, |tint| fade(tint, 0.16));
    p.bordered(rect, fill, rect.w * 0.28, 1.0, tint.map_or(t.border, |tint| fade(tint, 0.35)));
    icon::draw(p, glyph, (rect.x + rect.w * 0.5, rect.y + rect.h * 0.5), rect.w * 0.46, tint.unwrap_or(t.text));
}

/// A [`badge`] wearing a platform's mark instead of an icon, over whatever stood in `rect`.
pub(super) fn logo_badge(p: &mut Painter, rect: Rect, logo: Logo, tint: Option<Color>) {
    let t = p.theme;
    let fill = tint.map_or(t.surface, |tint| mix(t.surface, tint, 0.16));
    p.bordered(rect, fill, rect.w * 0.28, 1.0, tint.map_or(t.border, |tint| mix(t.border, tint, 0.35)));
    let center = (rect.x + rect.w * 0.5, rect.y + rect.h * 0.5);
    p.logo(logo, center, (rect.w * 0.56).round(), tint.unwrap_or(t.text));
}

/// A row of a settings list: a card `rect` with a badge, a title and a
/// line under it. What goes at its right is the caller's.
pub(super) fn row(
    p: &mut Painter,
    rect: Rect,
    (glyph, tint): (char, Option<Color>),
    title: &str,
    detail: &str,
    room: f32,
) {
    let t = p.theme;
    p.bordered(rect, t.surface, theme::RADIUS, 1.0, t.border);
    badge(p, Rect::new(rect.x + 12.0, rect.y + (rect.h - 34.0) * 0.5, 34.0, 34.0), glyph, tint);
    let width = rect.w - 60.0 - room;
    let mut title = p.layout(title, theme::LABEL, None);
    title.truncate(p.fonts, width);
    let mut detail = p.layout(detail, theme::TINY, None);
    detail.truncate(p.fonts, width);
    if detail.width() > 0.0 {
        p.text(&title, rect.x + 58.0, rect.y + rect.h * 0.5 - 17.0, t.text);
        p.text(&detail, rect.x + 58.0, rect.y + rect.h * 0.5 + 3.0, t.text_faint);
    } else {
        p.text(&title, rect.x + 58.0, rect.y + (rect.h - title.height()) * 0.5, t.text);
    }
}

/// A tile to pick a provider with: a badge (an icon, in a colour when it
/// has one) over its name. Returns whether it was clicked.
pub(super) fn tile(
    p: &mut Painter,
    ui: &mut Ui,
    rect: Rect,
    (glyph, tint): (char, Option<Color>),
    title: &str,
    detail: &str,
) -> bool {
    let t = p.theme;
    let hovered = ui.hovered(rect);
    let hover = ui.anim(id(("tile", title, rect.x.to_bits())), f32::from(u8::from(hovered)));
    p.bordered(rect, mix(t.surface, t.hover, hover), theme::RADIUS, 1.0, mix(t.border, t.border_focus, hover));
    badge(p, Rect::new(rect.x + 14.0, rect.y + 14.0, 30.0, 30.0), glyph, tint);
    p.label(title, theme::LABEL, rect.x + 14.0, rect.y + 54.0, t.text);
    let mut detail = p.layout(detail, theme::TINY, None);
    detail.truncate(p.fonts, rect.w - 28.0);
    p.text(&detail, rect.x + 14.0, rect.y + 73.0, t.text_faint);
    if hovered {
        ui.cursor = CursorIcon::Pointer;
    }
    ui.clicked(rect)
}

/// A pill the mouse can pick: `label` in `rect`, filled when `selected`.
/// Returns whether it was clicked.
pub(super) fn chip(p: &mut Painter, ui: &mut Ui, rect: Rect, label: &str, selected: bool) -> bool {
    let t = p.theme;
    let hovered = ui.hovered(rect);
    let hover = ui.anim(id(("chip", label, rect.x.to_bits(), rect.y.to_bits())), f32::from(u8::from(hovered)));
    let fill = if selected { t.accent } else { mix(t.surface, t.hover, hover) };
    p.bordered(rect, fill, rect.h * 0.5, 1.0, if selected { t.accent } else { t.border_strong });
    p.label_centered(label, theme::SMALL, rect, if selected { t.on_accent } else { mix(t.text_muted, t.text, hover) });
    if hovered {
        ui.cursor = CursorIcon::Pointer;
    }
    ui.clicked(rect)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A long line in a field: a click in it leaves the text where it is, and a drag held past the field's
    /// side slides the text on under the mouse, marking as it goes, to the end and no further.
    #[test]
    fn a_field_holds_still_under_a_click_and_slides_under_a_drag() {
        use crate::image::ImageAtlas;
        use crate::text::{Fonts, GlyphAtlas};
        use crate::theme::Scheme;
        let fonts = Fonts::load();
        let (mut atlas, mut images, mut instances) = (GlyphAtlas::default(), ImageAtlas::default(), Vec::new());
        let view = Rect::new(0.0, 0.0, 800.0, 600.0);
        let mut p = Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, Scheme::Black.palette());
        let field = Rect::new(100.0, 100.0, 200.0, 24.0);
        let mut editor = Editor::default();
        let words = (0..40).fold(String::new(), |words, n| words + "word" + &n.to_string() + " ");
        editor.insert(&words);
        let mut ui = Ui::default();
        let mut frame = |ui: &mut Ui, editor: &mut Editor, set: &dyn Fn(&mut Ui)| {
            ui.begin(0.016, 1.0);
            set(ui);
            line_field(&mut p, ui, field, editor, ("", theme::SMALL), true);
            ui.end();
        };
        frame(&mut ui, &mut editor, &|_| {});
        let slid = editor.slide();
        assert!(slid > 100.0, "the caret at the end shows");

        // A click in the middle: the caret goes there, the text stays put.
        frame(&mut ui, &mut editor, &|ui| {
            ui.mouse = (200.0, 110.0);
            ui.press(1.0);
        });
        assert!((editor.slide() - slid).abs() < f32::EPSILON, "{} moved to {}", slid, editor.slide());
        let clicked = editor.cursor();
        assert!(clicked < words.len());

        // Dragged left and held past the side: it slides back, frame after frame, marking all the way.
        let mut slides = Vec::new();
        for _ in 0..400 {
            frame(&mut ui, &mut editor, &|ui| ui.mouse = (40.0, 110.0));
            slides.push(editor.slide());
        }
        assert!(slides[1] < slides[0] && slides[0] < slid, "it slides on while held");
        assert!(editor.slide().abs() < f32::EPSILON && editor.selection() == (0..clicked), "to the start, marked");
        // Held past the right, back to the end and no further.
        for _ in 0..400 {
            frame(&mut ui, &mut editor, &|ui| ui.mouse = (700.0, 110.0));
        }
        assert!((editor.slide() - slid).abs() < 0.5 && editor.selection() == (clicked..words.len()));
        assert!(ui.animating, "it keeps drawing while held");
    }

    #[test]
    fn the_bar_is_dragged_and_holds_the_mouse_until_let_go() {
        // A view 216 tall over 1080 of content: a track of 200, a thumb of 40.
        let area = Rect::new(0.0, 0.0, 300.0, 216.0);
        let mut scroll = Scroll::default();
        let mut ui = Ui::default();
        ui.dt = 0.016;
        scroll.update(&mut ui, true);
        scroll.finish(&mut ui, 1080.0, area.h);
        scroll.bar = Some((area, 1080.0, false));
        // A press on the thumb (at the top) and a drag halfway down the track's free part.
        (ui.mouse, ui.pressed, ui.down) = ((292.0, 20.0), true, true);
        scroll.update(&mut ui, true);
        assert!(scroll.dragging() && ui.held, "the bar has the mouse");
        assert!(!ui.hovered(area), "and nothing under it reacts");
        (ui.pressed, ui.mouse.1) = (false, 100.0);
        let offset = scroll.update(&mut ui, true);
        assert!((offset - 432.0).abs() < 1.0, "half of the 864 there is to scroll, at once: {offset}");
        // Past the end it stops there; let go, it lets go.
        ui.mouse.1 = 900.0;
        assert!((scroll.update(&mut ui, true) - 864.0).abs() < 1.0);
        assert!(scroll.at_end());
        ui.down = false;
        scroll.update(&mut ui, true);
        assert!(!scroll.dragging());
        ui.end();
        assert!(!ui.held);
        // A press on the track away from the thumb brings the thumb's middle there.
        (ui.mouse, ui.pressed, ui.down) = ((292.0, 28.0), true, true);
        let offset = scroll.update(&mut ui, true);
        assert!(offset < 50.0, "the thumb's middle went to the press: {offset}");
        // Away from the bar, a press is the content's.
        (ui.down, ui.pressed) = (false, false);
        scroll.update(&mut ui, true);
        ui.end();
        (ui.mouse, ui.pressed, ui.down) = ((100.0, 100.0), true, true);
        scroll.update(&mut ui, true);
        assert!(!scroll.dragging() && !ui.held);
    }

    #[test]
    fn a_page_is_what_the_view_shows_less_two_lines() {
        let mut ui = Ui::default();
        let mut scroll = Scroll::default();
        ui.begin(0.016, 0.0);
        scroll.finish(&mut ui, 2000.0, 400.0);
        scroll.page(1.0);
        assert!(scroll.target.abs() < f32::EPSILON, "not before it was drawn: how much it shows is not known");
        scroll.bar = Some((Rect::new(0.0, 0.0, 300.0, 400.0), 2000.0, false));
        scroll.page(1.0);
        assert!((scroll.target - 352.0).abs() < f32::EPSILON, "{}", scroll.target);
        scroll.page(-0.5);
        assert!((scroll.target - 176.0).abs() < f32::EPSILON);
        // Never past an end, and all the way with one key.
        for _ in 0..9 {
            scroll.page(1.0);
        }
        assert!(scroll.at_end() && (scroll.target - 1600.0).abs() < f32::EPSILON);
        scroll.page(-99.0);
        assert!(scroll.target.abs() < f32::EPSILON);
        scroll.head_for(true);
        assert!(scroll.at_end());
        scroll.head_for(false);
        assert!(scroll.target.abs() < f32::EPSILON);
        // A very low view still moves by half of itself.
        scroll.bar = Some((Rect::new(0.0, 0.0, 300.0, 60.0), 2000.0, false));
        scroll.page(1.0);
        assert!((scroll.target - 30.0).abs() < f32::EPSILON);
    }

    #[test]
    fn scrolling_stays_inside_the_content_and_eases() {
        let mut ui = Ui::default();
        let mut scroll = Scroll::default();
        ui.begin(0.016, 0.0);
        scroll.finish(&mut ui, 1000.0, 400.0);
        // A big spin of the wheel cannot go past the end.
        ui.scroll = 5000.0;
        let first = scroll.update(&mut ui, true);
        assert!(first > 0.0 && first < 600.0 && ui.animating, "eases towards the end: {first}");
        ui.scroll = 0.0;
        for _ in 0..200 {
            scroll.update(&mut ui, true);
        }
        assert!((scroll.update(&mut ui, true) - 600.0).abs() < f32::EPSILON && scroll.at_end());
        assert_eq!(scroll.progress(), Some(1.0));
        // Content that shrinks takes the view with it; the wheel elsewhere is ignored.
        scroll.finish(&mut ui, 500.0, 400.0);
        assert!((scroll.update(&mut ui, false) - 100.0).abs() < f32::EPSILON);
        ui.scroll = -5000.0;
        assert!((scroll.update(&mut ui, false) - 100.0).abs() < f32::EPSILON, "not hovered");
        scroll.finish(&mut ui, 100.0, 400.0);
        assert_eq!(scroll.progress(), None);
        // A view with no room at all (a window squeezed small) is no reason to panic.
        assert_eq!(
            (thumb(-184.0, -168.0, 500.0), thumb(10.0, 26.0, 500.0), thumb(400.0, 416.0, 832.0)),
            (0.0, 10.0, 200.0)
        );
        scroll.reveal(40.0, 400.0, 100.0);
        assert!((scroll.target - 40.0).abs() < f32::EPSILON, "rows taller than the view show their top");
    }
}
