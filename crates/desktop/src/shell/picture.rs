//! A picture of the conversation, opened over the screen: first as large as fits and never larger than it
//! is, then as near as the user wants. A click goes near where it points and back again, the wheel as far
//! as it is turned, always about what is under the mouse; dragging moves it. A click beside it, the cross
//! or Esc puts it away.
//!
//! What is shown as it opens is made for exactly that size. Nearer than that it is drawn from the picture's
//! own pixels ([`Painter::opened`]), so what is small in it can be read; until those are there, the first
//! stands in.

use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState};
use winit::window::CursorIcon;

use crate::image::Lookup;
use crate::paint::{Painter, Rect, fade, mix};
use crate::theme;
use crate::ui::{Ui, icon, icon_button, id};

/// Space kept free around the picture.
const MARGIN: f32 = 56.0;
/// How much nearer a step of the buttons or the keys goes.
const STEP: f32 = 1.5;
/// How much nearer a logical pixel of the wheel goes, as a power of e: about a quarter for a notch.
const WHEEL: f32 = 0.0022;
/// How near it goes: this many of the screen's pixels for one of the picture's, or for a small one this
/// many times as large as it opened.
const NEAREST: (f32, f32) = (8.0, 4.0);
/// How much nearer a click goes where the picture's own size is hardly nearer.
const CLOSER: f32 = 2.5;
/// How far the mouse goes with its button down before it moves the picture rather than clicking on it.
const DRAGS: f32 = 4.0;
/// The size of the bar at its foot, and of a button in it.
const BAR: (f32, f32) = (164.0, 38.0);
const BUTTON: f32 = 30.0;

/// What a button of the bar or a key asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    Nearer,
    Further,
    /// As it opened.
    Fit,
}

/// A picture being looked at.
pub(super) struct Look {
    path: String,
    /// How many of the screen's pixels one of the picture's takes, or is on its way to; `None` for as it
    /// opened.
    near: Option<f32>,
    /// The same as it was last drawn.
    shown: Option<f32>,
    /// How far its middle is from the middle of the room, in logical pixels.
    moved: (f32, f32),
    /// What stays where it is while it comes nearer, from the middle of the room.
    about: (f32, f32),
    /// Where its middle was when the mouse took hold of it, and whether it was moved since.
    held: Option<((f32, f32), bool)>,
    asked: Option<Asked>,
}

impl Look {
    /// The picture file at `path`, to be looked at.
    pub fn new(path: String) -> Self {
        Self { path, near: None, shown: None, moved: (0.0, 0.0), about: (0.0, 0.0), held: None, asked: None }
    }

    /// One looked at from so `near`, with its middle `moved`, for a snapshot.
    #[cfg(test)]
    pub fn from_near(path: String, near: f32, moved: (f32, f32)) -> Self {
        Self { near: Some(near), shown: Some(near), moved, ..Self::new(path) }
    }

    /// A key was pressed: `+` and `-` go nearer and further, `0` shows all of it again. With Ctrl or Cmd they
    /// are the app's own zoom.
    pub fn key(&mut self, event: &KeyEvent, mods: ModifiersState) {
        if let Key::Character(typed) = &event.logical_key
            && !(mods.control_key() || mods.super_key() || mods.alt_key())
        {
            self.asked = match typed.as_str() {
                "+" | "=" => Some(Asked::Nearer),
                "-" | "_" => Some(Asked::Further),
                "0" => Some(Asked::Fit),
                _ => self.asked,
            };
        }
    }

    /// Draws it over `view`. Returns whether it was closed.
    pub fn draw(&mut self, p: &mut Painter, ui: &mut Ui, view: Rect) -> bool {
        let t = p.theme;
        let appear = ui.appear(id(("picture", &self.path)));
        p.rect(view, fade(t.scrim, appear), 0.0);
        // Under the title bar, whose buttons stay the window's.
        let top = view.y + theme::TITLE_HEIGHT;
        let under = Rect::new(view.x, top, view.w, view.bottom() - top);
        let room = under.inset(MARGIN);
        let bar = Rect::new(view.x + (view.w - BAR.0) * 0.5, view.bottom() - 9.0 - BAR.1, BAR.0, BAR.1);
        let cross = Rect::new(view.right() - 48.0, top + 10.0, 32.0, 32.0);
        let mut shown = None;
        match p.whole(&self.path, room) {
            Err(lookup) => {
                let note = if lookup == Lookup::Failed { "This picture cannot be shown." } else { "Opening…" };
                p.label_centered(note, theme::SMALL, room, t.on_scrim);
            }
            Ok(whole) => {
                // One that opened at its own size needs no other pixels than those.
                let own = if whole.own { Some(whole.pixels) } else { p.opened(&self.path) };
                let mut rect = whole.rect;
                if let Some(size) = own {
                    let over = under.contains(ui.mouse) && !bar.contains(ui.mouse) && !cross.contains(ui.mouse);
                    rect = self.moves(ui, (room, whole.rect), size, p.scale, over);
                    if self.near.is_some() {
                        // Whole pixels while it lies still, so that its own fall on the screen's.
                        let snap = |at: f32| if ui.animating { at } else { (at * p.scale).round() / p.scale };
                        (rect.x, rect.y) = (snap(rect.x), snap(rect.y));
                    }
                }
                let clip = p.push_clip(under);
                let fits = rect.w <= whole.rect.w + 0.5;
                if fits || whole.own || own.is_none() {
                    p.draw_whole(&whole, if fits { whole.rect } else { rect }, theme::RADIUS, t.bg);
                } else {
                    p.draw_opened(rect, theme::RADIUS, t.bg);
                }
                p.set_clip(clip);
                shown = Some(rect);
                if let Some(size) = own {
                    self.draw_bar(p, ui, bar, rect.w * p.scale / size.0 as f32);
                }
            }
        }
        // The cross sits on a disc of its own, so it reads over whatever the scrim dims.
        let over = ui.hovered(cross);
        let hover = ui.anim(id("picture-close"), f32::from(u8::from(over)));
        p.bordered(cross, mix(t.surface, t.hover, hover), 16.0, 1.0, t.border_strong);
        icon::draw(p, icon::X, (cross.x + 16.0, cross.y + 16.0), 15.0, mix(t.text_muted, t.text, hover));
        if over {
            ui.cursor = CursorIcon::Pointer;
        }
        // A click that began and ended beside the picture puts it away, as the cross does.
        let closes = |at: (f32, f32)| {
            cross.contains(at) || !(bar.contains(at) || shown.is_some_and(|shown: Rect| shown.contains(at)))
        };
        ui.released && closes(ui.mouse) && closes(ui.press_pos)
    }

    /// Follows the mouse, the wheel and the keys, and says where the picture of `size` pixels lies now; `over`:
    /// the mouse is on nothing else. It opened as large as `fitted`, in the middle of `room`.
    fn moves(&mut self, ui: &mut Ui, (room, fitted): (Rect, Rect), size: (u32, u32), scale: f32, over: bool) -> Rect {
        let (wide, tall) = (size.0.max(1) as f32 / scale, size.1.max(1) as f32 / scale);
        let middle = (room.x + room.w * 0.5, room.y + room.h * 0.5);
        let fit = fitted.w / wide;
        let nearest = NEAREST.0.max(fit * NEAREST.1);
        let now = self.near.unwrap_or(fit);
        let mouse = (ui.mouse.0 - middle.0, ui.mouse.1 - middle.1);
        let mut wanted = None;

        // The wheel, about what is under the mouse.
        let turned = std::mem::take(&mut ui.scroll);
        if over && turned != 0.0 {
            wanted = Some((now * (-turned * WHEEL).exp(), mouse));
        }
        // The buttons and the keys, about the middle of what is seen.
        match self.asked.take() {
            Some(Asked::Nearer) => wanted = Some((now * STEP, (0.0, 0.0))),
            Some(Asked::Further) => wanted = Some((now / STEP, (0.0, 0.0))),
            Some(Asked::Fit) => wanted = Some((fit, (0.0, 0.0))),
            None => {}
        }
        // The mouse takes hold of it, moves it, or only clicked.
        let last = self.shown.unwrap_or(fit);
        let lies = Rect::new(
            middle.0 + self.moved.0 - wide * last * 0.5,
            middle.1 + self.moved.1 - tall * last * 0.5,
            wide * last,
            tall * last,
        );
        let on = over && lies.contains(ui.mouse);
        if on && ui.pressed {
            self.held = Some((self.moved, false));
        }
        if let Some((from, dragged)) = &mut self.held {
            let by = (ui.mouse.0 - ui.press_pos.0, ui.mouse.1 - ui.press_pos.1);
            *dragged |= by.0.abs().max(by.1.abs()) > DRAGS;
            if *dragged && self.near.is_some() {
                self.moved = (from.0 + by.0, from.1 + by.1);
                ui.cursor = CursorIcon::Grabbing;
            }
            if !ui.down {
                // The second click of two is no other wish than the first.
                if ui.released && !*dragged && on && ui.clicks <= 1 {
                    let closer = if fit < 1.0 / 1.5 { 1.0 } else { fit * CLOSER };
                    wanted = Some((if self.near.is_some() { fit } else { closer }, mouse));
                }
                self.held = None;
            }
        }
        if let Some((near, about)) = wanted {
            let near = near.clamp(fit, nearest);
            self.near = (near > fit * 1.005).then_some(near);
            self.about = about;
            // Moved while it comes nearer: from where it is by then.
            if let Some((from, _)) = &mut self.held {
                *from = self.moved;
            }
        }

        // On its way there on a spring; as it opened, it follows the window at once.
        let (key, near) = (id(("picture-near", &self.path)), self.near.unwrap_or(fit));
        if self.near.is_none() && self.shown.is_none_or(|shown| (shown / fit - 1.0).abs() < 0.005 || shown < fit) {
            ui.hold(key, fit.ln());
        }
        let shown = ui.spring(key, near.ln()).exp();
        let grown = shown / self.shown.unwrap_or(shown);
        self.shown = Some(shown);
        let stays = |about: f32, moved: f32| about - (about - moved) * grown;
        self.moved = (stays(self.about.0, self.moved.0), stays(self.about.1, self.moved.1));
        // Its edges come as far in as they were when it opened.
        let (w, h) = (wide * shown, tall * shown);
        let reach = (((w - room.w) * 0.5).max(0.0), ((h - room.h) * 0.5).max(0.0));
        self.moved = (self.moved.0.clamp(-reach.0, reach.0), self.moved.1.clamp(-reach.1, reach.1));
        if on && ui.cursor == CursorIcon::Default {
            ui.cursor = if self.near.is_some() { CursorIcon::Grab } else { CursorIcon::ZoomIn };
        }
        Rect::new(middle.0 + self.moved.0 - w * 0.5, middle.1 + self.moved.1 - h * 0.5, w, h)
    }

    /// The bar at its foot: how near it is, and what goes nearer, further and back.
    fn draw_bar(&mut self, p: &mut Painter, ui: &mut Ui, bar: Rect, near: f32) {
        let t = p.theme;
        p.shadow(Rect::new(bar.x, bar.y + 4.0, bar.w, bar.h), fade(t.shadow, 0.6), bar.h * 0.5, 14.0);
        p.bordered(bar, t.surface, bar.h * 0.5, 1.0, t.border_strong);
        let y = bar.y + (bar.h - BUTTON) * 0.5;
        let place = |x: f32| Rect::new(x, y, BUTTON, BUTTON);
        let (less, more, fit) =
            (place(bar.x + 5.0), place(bar.right() - 5.0 - 2.0 * BUTTON - 2.0), place(bar.right() - 5.0 - BUTTON));
        for (at, glyph, asks, can) in [
            (less, icon::ZOOM_OUT, Asked::Further, self.near.is_some()),
            (more, icon::ZOOM_IN, Asked::Nearer, true),
            (fit, icon::FIT, Asked::Fit, self.near.is_some()),
        ] {
            if icon_button(p, ui, at, glyph, can) {
                self.asked = Some(asks);
                ui.animating = true;
            }
        }
        let percent = Rect::new(less.right(), y, more.x - less.right(), BUTTON);
        p.label_centered(&format!("{:.0}%", near * 100.0), theme::SMALL, percent, t.text_muted);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::ImageAtlas;
    use crate::text::{Fonts, GlyphAtlas};
    use crate::theme::Scheme;

    const VIEW: Rect = Rect::new(0.0, 0.0, 1200.0, 800.0);

    /// A window with a picture of `size` pixels open in it.
    struct Desk {
        fonts: Fonts,
        atlases: (GlyphAtlas, ImageAtlas),
        ui: Ui,
        look: Look,
        size: (u32, u32),
        time: f32,
    }

    impl Desk {
        fn new(size: (u32, u32)) -> Self {
            let atlases = (GlyphAtlas::default(), ImageAtlas::default());
            let look = Look::new("shot.png".into());
            let mut desk = Self { fonts: Fonts::load(), atlases, ui: Ui::default(), look, size, time: 0.0 };
            for _ in 0..3 {
                desk.frame(|_| ());
            }
            desk
        }

        /// Draws a frame that takes long enough for all that moves to arrive, with the mouse as `set` leaves
        /// it. Returns whether the picture was closed.
        fn frame(&mut self, set: impl FnOnce(&mut Ui)) -> bool {
            self.time += 1.0;
            let mut instances = Vec::new();
            self.ui.begin(1.0, self.time);
            self.ui.focused = true;
            set(&mut self.ui);
            let palette = Scheme::Black.palette();
            let (glyphs, images) = (&mut self.atlases.0, &mut self.atlases.1);
            let mut p = Painter::new(&self.fonts, (glyphs, images), &mut instances, 1.0, VIEW, palette);
            let closed = self.look.draw(&mut p, &mut self.ui, VIEW);
            self.ui.end();
            for key in self.atlases.1.take_wanted() {
                let (w, h) = atroxabot_core::picture::fit(self.size, (key.w, key.h));
                self.atlases.1.insert(key, Ok((vec![255; w as usize * h as usize * 4], w, h)));
            }
            closed
        }

        /// The left button goes down at `from` and up at `to`.
        fn drag(&mut self, from: (f32, f32), to: (f32, f32)) -> bool {
            self.frame(|ui| {
                ui.mouse = from;
                ui.press(ui.time);
            });
            self.frame(|ui| ui.mouse = to);
            self.frame(|ui| (ui.down, ui.released) = (false, true)) | self.frame(|_| ())
        }

        /// Which of the picture's pixels is at `at`.
        fn pixel(&self, at: (f32, f32)) -> (f32, f32) {
            let room = Rect::new(0.0, theme::TITLE_HEIGHT, VIEW.w, VIEW.h - theme::TITLE_HEIGHT);
            let near = self.look.shown.expect("drawn");
            let of = |at: f32, middle: f32, moved: f32, size: u32| (at - middle - moved) / near + size as f32 * 0.5;
            (
                of(at.0, room.x + room.w * 0.5, self.look.moved.0, self.size.0),
                of(at.1, room.y + room.h * 0.5, self.look.moved.1, self.size.1),
            )
        }
    }

    fn close(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 1.5 && (a.1 - b.1).abs() < 1.5
    }

    #[test]
    fn a_click_goes_near_what_it_points_at_and_back() {
        let mut desk = Desk::new((4000, 2000));
        let fit = desk.look.shown.expect("drawn");
        assert!((fit - 1088.0 / 4000.0).abs() < 0.01, "it opens as large as fits: {fit}");
        let at = (400.0, 350.0);
        let under = desk.pixel(at);
        assert!(!desk.drag(at, at));
        assert_eq!(desk.look.shown.map(|near| (near * 100.0).round()), Some(100.0), "its own size");
        assert!(close(desk.pixel(at), under), "{:?} was {under:?}", desk.pixel(at));
        // Dragged, it goes with the mouse, and that is no click.
        assert!(!desk.drag(at, (300.0, 300.0)));
        assert!(close(desk.pixel((300.0, 300.0)), under) && desk.look.near.is_some());
        // The next click shows all of it again, in the middle.
        desk.time += 1.0;
        assert!(!desk.drag(at, at));
        assert_eq!((desk.look.near, desk.look.moved), (None, (0.0, 0.0)));
        assert!((desk.look.shown.expect("drawn") - fit).abs() < 0.001);
        // Beside it, a click puts it away; and one that began on it does not.
        assert!(!desk.drag(at, (30.0, 400.0)));
        assert!(desk.drag((30.0, 400.0), (30.0, 400.0)));
    }

    #[test]
    fn the_wheel_goes_near_about_the_mouse_and_never_past_its_ends() {
        let mut desk = Desk::new((4000, 2000));
        let fit = desk.look.shown.expect("drawn");
        let at = (700.0, 420.0);
        let under = desk.pixel(at);
        for _ in 0..3 {
            desk.frame(|ui| (ui.mouse, ui.scroll) = (at, -100.0));
        }
        desk.frame(|_| ());
        assert!(desk.look.shown.expect("drawn") > fit * 1.8);
        assert!(close(desk.pixel(at), under), "{:?} was {under:?}", desk.pixel(at));
        for _ in 0..60 {
            desk.frame(|ui| ui.scroll = -100.0);
        }
        assert_eq!(desk.look.shown.map(f32::round), Some(NEAREST.0));
        // Moved as far as it goes, its edge is where the room for it begins.
        desk.drag(at, (90_000.0, 420.0));
        assert!(desk.pixel((MARGIN, 0.0)).0.abs() < 1.0, "{:?}", desk.pixel((MARGIN, 0.0)));
        for _ in 0..60 {
            desk.frame(|ui| (ui.mouse, ui.scroll) = (at, 100.0));
        }
        assert_eq!((desk.look.near, desk.look.moved), (None, (0.0, 0.0)), "all of it is as far as it goes");
    }

    #[test]
    fn a_small_picture_opens_at_its_own_size_and_comes_nearer_too() {
        let mut desk = Desk::new((256, 256));
        assert_eq!(desk.look.shown, Some(1.0));
        assert!(desk.atlases.1.opened("other").is_none());
        // The buttons of the bar: nearer, further, all of it.
        let y = VIEW.bottom() - 9.0 - BAR.1 * 0.5;
        let (less, more) = (VIEW.w * 0.5 - BAR.0 * 0.5 + 20.0, VIEW.w * 0.5 + BAR.0 * 0.5 - 5.0 - BUTTON * 1.5 - 2.0);
        assert!(!desk.drag((more, y), (more, y)));
        assert_eq!(desk.look.shown.map(|near| (near * 10.0).round()), Some(15.0));
        assert!(!desk.drag((less, y), (less, y)));
        assert_eq!(desk.look.near, None);
    }
}
