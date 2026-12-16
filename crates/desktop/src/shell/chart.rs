//! A diagram of the conversation, opened large over the screen: first as large as fits, then as
//! the wheel says, moved by dragging it. The cross, Esc or a click beside it puts it away.

use atroxabot_diagram::Scene;
use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState};
use winit::window::CursorIcon;

use super::Action;
use crate::diagram::{Measurer, Picture};
use crate::paint::{Painter, Rect, fade};
use crate::theme;
use crate::ui::{self, ButtonStyle, Ui, icon, id};

/// Space kept free around the sheet the diagram lies on.
const MARGIN: f32 = 40.0;
/// How tall the bar over the diagram is.
const BAR: f32 = 44.0;
/// Room between the diagram and the sheet's edge when all of it shows.
const PAD: f32 = 32.0;
/// How much larger one step makes it.
const STEP: f32 = 1.1;
/// The fewest and the most steps from its own size: a seventh of it, and seven times it.
const STEPS: (f32, f32) = (-20.0, 20.0);
/// How far the wheel turns for one step, in logical pixels.
const NOTCH: f32 = 40.0;
/// How long the copy button says it copied, in seconds.
const COPIED: f32 = 1.5;

/// A diagram shown large.
pub(super) struct Chart {
    /// The text it is drawn from.
    source: String,
    /// What tells it from another diagram, for how it comes in.
    key: u64,
    /// What the text came to, once it was first drawn: the fonts are the painter's.
    laid: Option<Laid>,
    /// How many steps larger than its own size it is shown; `None` for as large as fits.
    level: Option<f32>,
    /// How far its middle is from the sheet's.
    moved: (f32, f32),
    /// Where its middle was when the drag that moves it began.
    held: Option<(f32, f32)>,
    /// When its text was copied.
    copied: f32,
    /// What a key asked for, done when it is next drawn.
    asked: Option<Asked>,
}

/// What a button of the bar or a key asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// Two steps larger.
    Larger,
    /// Two steps smaller.
    Smaller,
    /// As large as fits, in the middle: as it opened.
    Fit,
}

/// A diagram laid out, and drawn ready at one size.
struct Laid {
    name: &'static str,
    scene: Scene,
    /// The scene drawn ready, once it is known how large.
    picture: Option<Picture>,
    /// The size the picture was made for, and the screen's scale.
    made: (f32, f32),
    /// The room the scene was laid out for.
    room: f32,
}

impl Chart {
    /// The diagram that `source` describes, to be shown large.
    pub(super) fn new(source: String) -> Self {
        let key = id(("chart", &source));
        Self {
            source,
            key,
            laid: None,
            level: None,
            moved: (0.0, 0.0),
            held: None,
            copied: f32::NEG_INFINITY,
            asked: None,
        }
    }

    /// A key was pressed: `+` and `-` make it larger and smaller, `0` fits it again. With Ctrl
    /// or Cmd they are the app's own zoom, and nothing of the diagram's.
    pub(super) fn key(&mut self, event: &KeyEvent, mods: ModifiersState) {
        if mods.control_key() || mods.super_key() || mods.alt_key() {
            return;
        }
        if let Key::Character(typed) = &event.logical_key {
            self.asked = match typed.as_str() {
                "+" | "=" => Some(Asked::Larger),
                "-" | "_" => Some(Asked::Smaller),
                "0" => Some(Asked::Fit),
                _ => self.asked,
            };
        }
    }

    /// Has it laid out again: its words show differently now (streamer mode).
    pub(super) fn lay_out_again(&mut self) {
        self.laid = None;
    }

    /// Draws it over `view`. Returns whether it was closed.
    pub(super) fn draw(&mut self, p: &mut Painter, ui: &mut Ui, view: Rect, actions: &mut Vec<Action>) -> bool {
        let t = p.theme;
        let appear = ui.appear(self.key);
        p.rect(view, fade(t.scrim, appear), 0.0);
        // Under the title bar, whose buttons stay the window's.
        let top = view.y + theme::TITLE_HEIGHT;
        let sheet =
            Rect::new(view.x + MARGIN, top + MARGIN * 0.5, view.w - 2.0 * MARGIN, view.bottom() - top - MARGIN * 1.5);
        let body = Rect::new(sheet.x + 1.0, sheet.y + BAR, sheet.w - 2.0, sheet.h - BAR - 1.0);
        if sheet.w < 120.0 || body.h < 60.0 {
            return true;
        }
        p.shadow_under(sheet, fade(t.shadow, appear), theme::CANVAS_RADIUS, 28.0, (sheet, theme::CANVAS_RADIUS, t.bg));
        p.bordered(sheet, t.bg, theme::CANVAS_RADIUS, 1.0, t.border_strong);
        p.rect(Rect::new(sheet.x, sheet.y + BAR - 1.0, sheet.w, 1.0), t.border, 0.0);

        // Laid out for the room there is, so that what fills its width (a chart over time) does.
        let room = (body.w - 2.0 * PAD).max(1.0);
        if self
            .laid
            .as_ref()
            .is_none_or(|laid| (laid.room - room).abs() > 0.5 || (laid.made.1 - p.scale).abs() > f32::EPSILON)
        {
            let Some(diagram) = atroxabot_diagram::parse(&self.source) else { return true };
            let scene = diagram.layout(&Measurer { fonts: p.fonts, scale: p.scale }, room);
            self.laid = Some(Laid { name: diagram.kind.name(), scene, picture: None, made: (1.0, p.scale), room });
        }
        let Some(laid) = self.laid.as_mut() else { return true };
        if laid.scene.width <= 0.0 || laid.scene.height <= 0.0 {
            return true;
        }
        // As large as fits, in whole steps, and never larger than twice its size by itself.
        let fits = ((body.w - 2.0 * PAD) / laid.scene.width).min((body.h - 2.0 * PAD) / laid.scene.height);
        let fitted = (fits.max(0.01).ln() / STEP.ln()).floor().clamp(STEPS.0, 7.0);

        let over_body = ui.hovered(body);
        let turned = std::mem::take(&mut ui.scroll);
        let mut level = self.level.unwrap_or(fitted);
        // The place under the mouse stays under it while the wheel turns.
        let mut toward = None;
        if over_body && turned != 0.0 {
            level = (level - turned / NOTCH).clamp(STEPS.0, STEPS.1);
            toward = Some(ui.mouse);
        }

        // The bar: what it is, how large, and what to do with it.
        let line = sheet.y + (BAR - 16.0) * 0.5;
        p.label(laid.name, theme::CAPTION, sheet.x + 18.0, line + 1.0, t.text_faint);
        let button = |place: f32, wide: f32| Rect::new(sheet.right() - place, sheet.y + 8.0, wide, BAR - 16.0);
        let close = button(40.0, 28.0);
        let copy = button(40.0 + 8.0 + 72.0, 72.0);
        let (fit, more, less) = (button(152.0 + 28.0, 28.0), button(184.0 + 28.0, 28.0), button(280.0 + 28.0, 28.0));
        let closed = ui::icon_button(p, ui, close, icon::X, true);
        let said = if ui.time - self.copied < COPIED { "✓ Copied" } else { "Copy" };
        if ui::button(p, ui, copy, said, ButtonStyle::Ghost, true) {
            actions.push(Action::Copy(self.source.clone()));
            self.copied = ui.time;
        }
        let mut asked = self.asked.take();
        if ui::icon_button(p, ui, fit, icon::FIT, self.level.is_some() || self.moved != (0.0, 0.0)) {
            asked = Some(Asked::Fit);
        }
        if ui::icon_button(p, ui, more, icon::ZOOM_IN, level < STEPS.1) {
            asked = Some(Asked::Larger);
        }
        if ui::icon_button(p, ui, less, icon::ZOOM_OUT, level > STEPS.0) {
            asked = Some(Asked::Smaller);
        }
        // Twice on it puts it back as it opened.
        if over_body && ui.pressed && ui.clicks == 2 {
            asked = Some(Asked::Fit);
        }
        match asked {
            Some(Asked::Larger) => level = (level.round() + 2.0).min(STEPS.1),
            Some(Asked::Smaller) => level = (level.round() - 2.0).max(STEPS.0),
            Some(Asked::Fit) => (self.level, self.moved, level) = (None, (0.0, 0.0), fitted),
            None => {}
        }
        let percent = Rect::new(less.right(), less.y, more.x - less.right(), less.h);
        p.label_centered(&format!("{:.0}%", STEP.powf(level.round()) * 100.0), theme::SMALL, percent, t.text_muted);
        let size = STEP.powf(level.round());
        if (level - self.level.unwrap_or(fitted)).abs() > f32::EPSILON {
            let before = STEP.powf(self.level.unwrap_or(fitted).round());
            let middle = (body.x + body.w * 0.5 + self.moved.0, body.y + body.h * 0.5 + self.moved.1);
            let anchor = toward.unwrap_or((body.x + body.w * 0.5, body.y + body.h * 0.5));
            // What was under the anchor is under it again at the new size.
            let grow = size / before;
            self.moved.0 += (anchor.0 - middle.0) * (1.0 - grow);
            self.moved.1 += (anchor.1 - middle.1) * (1.0 - grow);
            self.level = Some(level);
        }
        if (laid.made.0 - size).abs() > f32::EPSILON {
            (laid.picture, laid.made.0) = (None, size);
        }
        let picture = laid.picture.get_or_insert_with(|| Picture::new(p.fonts, p.scale, &laid.scene, size));

        // Dragged by the mouse; never so far that none of it is left to take hold of.
        if over_body && ui.pressed {
            self.held = Some(self.moved);
        }
        if let Some(from) = self.held {
            if ui.down {
                self.moved = (from.0 + ui.mouse.0 - ui.press_pos.0, from.1 + ui.mouse.1 - ui.press_pos.1);
                ui.cursor = CursorIcon::Grabbing;
            } else {
                self.held = None;
            }
        } else if over_body {
            ui.cursor = CursorIcon::Grab;
        }
        let (wide, tall) = picture.size;
        let reach = ((f32::midpoint(wide, body.w) - 48.0).max(0.0), (f32::midpoint(tall, body.h) - 48.0).max(0.0));
        self.moved = (self.moved.0.clamp(-reach.0, reach.0), self.moved.1.clamp(-reach.1, reach.1));

        let inner = p.push_clip(body);
        let corner = (body.x + (body.w - wide) * 0.5 + self.moved.0, body.y + (body.h - tall) * 0.5 + self.moved.1);
        picture.draw(p, (corner.0.round(), corner.1.round()), t.bg);
        p.set_clip(inner);

        // A click that began and ended beside the sheet puts it away, as the cross does: beside it,
        // not on the title bar, whose buttons are the window's.
        let beside = |at: (f32, f32)| at.1 >= top && !sheet.contains(at);
        closed || (ui.released && beside(ui.mouse) && beside(ui.press_pos))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::ImageAtlas;
    use crate::text::{Fonts, GlyphAtlas};
    use crate::theme::Scheme;

    /// Draws `chart` once over a window of 1200 by 800 with the mouse as `set` leaves it.
    fn frame(chart: &mut Chart, fonts: &Fonts, set: impl FnOnce(&mut Ui)) -> (bool, usize, Vec<Action>) {
        let (mut atlas, mut images, mut instances) = (GlyphAtlas::default(), ImageAtlas::default(), Vec::new());
        let view = Rect::new(0.0, 0.0, 1200.0, 800.0);
        let mut p = Painter::new(fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, Scheme::Black.palette());
        let mut ui = Ui::default();
        ui.begin(1.0, 10.0);
        ui.focused = true;
        set(&mut ui);
        let mut actions = Vec::new();
        let closed = chart.draw(&mut p, &mut ui, view, &mut actions);
        ui.end();
        (closed, instances.len(), actions)
    }

    #[test]
    fn a_diagram_opens_as_large_as_fits_and_follows_the_wheel_and_the_mouse() {
        let fonts = Fonts::load();
        let mut chart = Chart::new("flowchart LR\n A[Start] --> B{Sure?} --> C[(Store)]".to_owned());
        let (closed, drawn, _) = frame(&mut chart, &fonts, |ui| ui.mouse = (600.0, 400.0));
        assert!(!closed && drawn > 20 && chart.level.is_none());
        let opened = chart.laid.as_ref().map(|laid| laid.made.0).unwrap();
        assert!(opened > 1.0, "a small diagram opens larger than it is: {opened}");
        // The wheel makes it larger around the mouse: what was under it stays under it.
        let before = chart.laid.as_ref().and_then(|laid| laid.picture.as_ref()).map(|picture| picture.size).unwrap();
        let at = (700.0, 450.0);
        frame(&mut chart, &fonts, |ui| (ui.mouse, ui.scroll) = (at, -2.0 * NOTCH));
        let after = chart.laid.as_ref().and_then(|laid| laid.picture.as_ref()).map(|picture| picture.size).unwrap();
        assert!((after.0 / before.0 - STEP * STEP).abs() < 0.01, "{before:?} {after:?}");
        let middle = (600.0, 36.0 + 20.0 + BAR + (800.0 - 36.0 - 60.0 - BAR - 1.0) * 0.5);
        let grown = STEP * STEP;
        assert!((chart.moved.0 - (at.0 - middle.0) * (1.0 - grown)).abs() < 0.5, "{:?}", chart.moved);
        // A drag moves it; twice on it puts it back.
        frame(&mut chart, &fonts, |ui| {
            (ui.mouse, ui.press_pos, ui.pressed, ui.down, ui.clicks) = (at, at, true, true, 1);
        });
        let held = chart.moved;
        frame(&mut chart, &fonts, |ui| (ui.mouse, ui.press_pos, ui.down) = ((at.0 + 30.0, at.1 - 12.0), at, true));
        assert!((chart.moved.0 - held.0 - 30.0).abs() < 0.01 && (chart.moved.1 - held.1 + 12.0).abs() < 0.01);
        frame(&mut chart, &fonts, |ui| (ui.mouse, ui.press_pos, ui.pressed, ui.clicks) = (at, at, true, 2));
        assert!(chart.level.is_none() && chart.moved == (0.0, 0.0));
        // What a key asks for is done at the next frame, around the middle.
        for (asked, grows) in [(Asked::Larger, STEP * STEP), (Asked::Smaller, 1.0)] {
            chart.asked = Some(asked);
            frame(&mut chart, &fonts, |_| {});
            let now = chart.laid.as_ref().and_then(|laid| laid.picture.as_ref()).map(|picture| picture.size).unwrap();
            assert!((now.0 / before.0 - grows).abs() < 0.01 && chart.moved == (0.0, 0.0), "{asked:?}: {now:?}");
        }
        chart.asked = Some(Asked::Fit);
        frame(&mut chart, &fonts, |_| {});
        assert!(chart.level.is_none());
        // Copy gives its text; a click beside the sheet closes it, one on it does not.
        let copy = (1200.0 - MARGIN - 80.0, 36.0 + 20.0 + 22.0);
        let (_, _, actions) =
            frame(&mut chart, &fonts, |ui| (ui.mouse, ui.press_pos, ui.released) = (copy, copy, true));
        assert!(matches!(&actions[..], [Action::Copy(text)] if text.starts_with("flowchart LR")));
        assert!(!frame(&mut chart, &fonts, |ui| (ui.mouse, ui.press_pos, ui.released) = (at, at, true)).0);
        // Nor does one on the title bar, whose buttons are the window's.
        let bar = (1100.0, 14.0);
        assert!(!frame(&mut chart, &fonts, |ui| (ui.mouse, ui.press_pos, ui.released) = (bar, bar, true)).0);
        let beside = (12.0, 500.0);
        assert!(frame(&mut chart, &fonts, |ui| (ui.mouse, ui.press_pos, ui.released) = (beside, beside, true)).0);
        // What is no diagram closes at once.
        assert!(frame(&mut Chart::new("not a diagram".to_owned()), &fonts, |_| {}).0);
    }
}
