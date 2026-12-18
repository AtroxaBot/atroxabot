//! The pill: what floats over every program while the user dictates into one of them, so they see that they
//! are heard, what was heard, and what became of it.
//!
//! It is drawn with the app's own painter, fonts and colours, into a picture beside the window
//! ([`Renderer::draw_aside`]) that the platform shows over everything ([`crate::elsewhere`]): no second
//! renderer, and nothing of it exists while nobody dictates. It never takes the keyboard or a click.

use std::time::{Duration, Instant};

use crate::elsewhere::{self, Picture, Screen};
use crate::gpu::{Instance, Renderer};
use crate::image::ImageAtlas;
use crate::paint::{Painter, Rect, fade, mix};
use crate::text::{Fonts, GlyphAtlas, Run, TextLayout};
use crate::theme::{self, Palette};
use crate::ui::icon;

/// The picture's size in logical pixels: room for the widest pill and its shadow.
const CANVAS: (f32, f32) = (700.0, 128.0);
/// Where the pill's top is in the picture, and how high it is with one line of words.
const TOP: f32 = 18.0;
const HEIGHT: f32 = 44.0;
/// From the pill's edge to what is in it, and between its parts.
const SIDE: f32 = 18.0;
const BETWEEN: f32 = 12.0;
/// How wide the sound is, and a bar of it, and from one bar to the next.
const SOUND: f32 = 52.0;
const BAR_W: f32 = 2.5;
const BAR_STEP: f32 = 5.0;
/// The widest the words get.
const WORDS: f32 = 470.0;
/// How many letters of what was heard are looked at for the end that fits: more never does.
const LETTERS: usize = 110;
/// From the edge of the screen to the pill.
const AWAY: f32 = 26.0;
/// How far it comes in from.
const SLIDE: f32 = 10.0;
/// A frame of it while something moves, and how often it is looked at while nothing does.
const FRAME: Duration = Duration::from_millis(16);
const LOOK: Duration = Duration::from_millis(120);

/// What the pill is there for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    /// The user speaks.
    #[default]
    Listening,
    /// What they said is being written down or tidied.
    Working,
    /// Something to know that is no problem.
    Done,
    /// Something went wrong.
    Problem,
}

/// What the pill shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pill {
    /// What it is there for.
    pub mode: Mode,
    /// How loud it was, bar by bar, the newest last.
    pub levels: Vec<f32>,
    /// How far the next bar is on its way, `0..=1`; while it is worked on, how far the light that says so is.
    pub on_its_way: f32,
    /// What was heard and will not change any more.
    pub sure: String,
    /// What was heard and still may.
    pub guess: String,
    /// A few words under no heading: how to end it, what it is doing, or what became of it.
    pub hint: String,
}

/// What a frame of the pill is drawn with: the app's own.
pub struct Tools<'a> {
    /// The fonts.
    pub fonts: &'a Fonts,
    /// The atlases of glyphs and pictures.
    pub atlases: (&'a mut GlyphAtlas, &'a mut ImageAtlas),
    /// The colours.
    pub palette: &'a Palette,
    /// What draws; none while the GPU is lost.
    pub renderer: Option<&'a mut Renderer>,
    /// The interface's zoom, `1.0` for none.
    pub zoom: f32,
    /// The system asks for less motion.
    pub still: bool,
    /// It goes at the bottom of the screen rather than at its top.
    pub below: bool,
}

/// The pill as it floats: how far it has come in, how wide it is, and on which screen.
#[derive(Default)]
pub struct Floating {
    instances: Vec<Instance>,
    /// What it shows, kept while it goes.
    pill: Pill,
    /// How far it is there, `0..=1`.
    there: f32,
    /// How wide it is right now; it grows with what it shows.
    width: f32,
    screen: Option<Screen>,
    /// When it was last drawn.
    drawn: Option<Instant>,
    /// A picture of it is out.
    up: bool,
    /// What the picture that is out shows, when nothing of it moves.
    settled: Option<Pill>,
}

impl Floating {
    /// Whether anything of it is on the screen.
    #[must_use]
    pub fn is_up(&self) -> bool {
        self.up
    }

    /// Draws the pill as it is now: `wanted`, or going away. `show` puts the picture on the screen, or takes
    /// it off with `None`. Returns when it is to be drawn next, if at all.
    pub fn step(&mut self, wanted: Option<Pill>, tools: Tools, show: impl Fn(Option<Picture>)) -> Option<Instant> {
        let now = Instant::now();
        let coming = wanted.is_some();
        if let Some(pill) = wanted {
            if !self.up {
                // Where the user looks: the screen their pointer is on.
                (self.screen, self.there, self.width) = (elsewhere::screen(), 0.0, 0.0);
            }
            self.pill = pill;
        }
        let Some(screen) = self.screen else {
            // Nowhere to show it here.
            return None;
        };
        let dt = self.drawn.map_or(0.0, |drawn| now.duration_since(drawn).as_secs_f32().min(0.05));
        let ease = if tools.still { 1.0 } else { 1.0 - (-dt * 18.0).exp() };
        let target = f32::from(u8::from(coming));
        self.there += (target - self.there) * ease;
        if (target - self.there).abs() < 0.01 {
            self.there = target;
        }
        if !coming && self.there <= 0.0 {
            if std::mem::take(&mut self.up) {
                show(None);
            }
            (self.screen, self.drawn, self.settled) = (None, None, None);
            return None;
        }
        // Nothing of it changed since the picture that is out: that one stays.
        let moves = !tools.still && matches!(self.pill.mode, Mode::Listening | Mode::Working);
        if coming && self.there >= 1.0 && self.settled.as_ref() == Some(&self.pill) {
            self.drawn = Some(now);
            return Some(now + LOOK);
        }

        let scale = screen.scale * tools.zoom;
        let fits = (screen.size.0 as f32 / scale - 12.0).max(120.0);
        let canvas = Rect::new(0.0, 0.0, CANVAS.0.min(fits), CANVAS.1);
        let size = ((canvas.w * scale).round() as u32, (canvas.h * scale).round() as u32);
        let Tools { fonts, atlases: (atlas, images), palette, renderer, below, still, .. } = tools;
        let Some(renderer) = renderer else { return Some(now + LOOK) };
        let mut widened = false;
        // A second pass runs only if the glyph atlas overflowed.
        for _ in 0..2 {
            let mut painter =
                Painter::new(fonts, (&mut *atlas, &mut *images), &mut self.instances, scale, canvas, palette);
            let wide = draw(&mut painter, &self.pill, canvas, self.width);
            widened = (wide - self.width).abs() > 0.5;
            if !painter.atlas_full {
                // It grows towards what it holds; the first time it is that wide at once.
                self.width = if self.width <= 0.0 || still { wide } else { self.width + (wide - self.width) * ease };
                break;
            }
            atlas.clear();
        }
        let pixels = renderer.draw_aside(size, &self.instances, &mut atlas.uploads, &mut images.uploads, scale);
        let Some(mut pixels) = pixels else { return Some(now + LOOK) };
        if self.there < 1.0 {
            // Colours are multiplied by their alpha already: all of it fades as one.
            let there = (self.there * 256.0) as u32;
            for value in &mut pixels {
                *value = ((u32::from(*value) * there) >> 8) as u8;
            }
        }
        let slide = ((1.0 - self.there) * SLIDE * scale).round() as i32;
        let x = screen.at.0 + (screen.size.0 - size.0 as i32) / 2;
        let y = if below {
            let high = ((TOP + HEIGHT + AWAY) * scale).round() as i32;
            screen.at.1 + screen.size.1 - high + slide
        } else {
            screen.at.1 + ((AWAY - TOP) * scale).round() as i32 - slide
        };
        show(Some(Picture { size, pixels, at: (x, y) }));
        (self.up, self.drawn) = (true, Some(now));
        let easing = self.there < 1.0 || widened || !coming;
        self.settled = (!easing && !moves).then(|| self.pill.clone());
        Some(now + if easing || moves { FRAME } else { LOOK })
    }
}

/// The end of what was heard that fits `width`, in whole words: what will not change in the text's ink,
/// what still may in a fainter one.
fn words(p: &Painter, sure: &str, guess: &str, width: f32) -> Option<TextLayout> {
    let heard = format!("{sure}{guess}");
    let lead = heard.len() - heard.trim_start().len();
    let (heard, sure) = (heard.trim(), sure.len().saturating_sub(lead));
    if heard.is_empty() {
        return None;
    }
    let faint = Run { ink: 1, ..Run::plain(theme::BODY.font) };
    // No more letters than could ever fit, from where a word begins.
    let mut from = heard.char_indices().rev().nth(LETTERS).map_or(0, |(at, _)| at);
    let mut cut = from > 0;
    loop {
        if cut {
            // On to where the next word begins; a word without end is cut where it is.
            from = heard[from..].find(' ').map_or(from, |space| from + space + 1);
        }
        let shown = &heard[from.min(heard.len())..];
        // What was left out is said by dots, as faint as what may change.
        let (text, dots) = if from > 0 { (format!("… {shown}"), "… ".len()) } else { (shown.to_owned(), 0) };
        let changing = dots + sure.saturating_sub(from).min(shown.len());
        let mut spans = Vec::new();
        if dots > 0 {
            spans.push((0..dots, faint));
        }
        if changing < text.len() {
            spans.push((changing..text.len(), faint));
        }
        let layout = TextLayout::rich(p.fonts, &text, &spans, theme::BODY, None, p.scale);
        if layout.width() <= width || !shown.contains(' ') {
            return Some(layout);
        }
        cut = true;
    }
}

/// Draws `pill` in the middle of `canvas`, `width` wide (what it holds decides, for nothing yet), and
/// returns how wide it wants to be.
pub fn draw(p: &mut Painter, pill: &Pill, canvas: Rect, width: f32) -> f32 {
    let t = p.theme;
    let most = (canvas.w - 2.0 * 28.0).max(100.0);
    let room = (most - 2.0 * SIDE - SOUND - BETWEEN).min(WORDS);
    let listening = pill.mode == Mode::Listening;
    let sounds = matches!(pill.mode, Mode::Listening | Mode::Working);
    let heard = if listening { words(p, &pill.sure, &pill.guess, room) } else { None };
    let said = match pill.mode {
        _ if heard.is_some() => None,
        Mode::Working if pill.hint.is_empty() => Some("Writing"),
        _ => Some(pill.hint.as_str()).filter(|hint| !hint.is_empty()),
    };
    let told = said.map(|said| p.layout(said, theme::SMALL, Some(room)));
    let text_w = heard.as_ref().or(told.as_ref()).map_or(0.0, |layout| layout.width().ceil());
    let text_h = heard.as_ref().or(told.as_ref()).map_or(0.0, TextLayout::height);
    let first = if sounds { SOUND } else { 16.0 };
    let wide = (2.0 * SIDE + first + if text_w > 0.0 { BETWEEN + text_w } else { 0.0 }).min(most);
    let width = if width > 0.0 { width } else { wide };
    let height = HEIGHT.max(text_h + 22.0);
    let rect = Rect::new((canvas.x + (canvas.w - width) * 0.5).round(), canvas.y + TOP, width.round(), height);
    let radius = HEIGHT * 0.5;
    p.shadow(Rect::new(rect.x, rect.y + 8.0, rect.w, rect.h), fade(t.shadow, 0.9), radius, 24.0);
    p.bordered(rect, t.surface, radius, 1.0, t.border_strong);

    let inside = Rect::new(rect.x + SIDE, rect.y, rect.w - 2.0 * SIDE, rect.h);
    let clip = p.push_clip(inside);
    let mid = rect.y + HEIGHT * 0.5;
    let area = Rect::new(inside.x, rect.y + 9.0, SOUND, HEIGHT - 18.0);
    match pill.mode {
        Mode::Listening => sound(p, area, &pill.levels, pill.on_its_way),
        Mode::Working => working(p, area, pill.on_its_way),
        Mode::Done => icon::draw(p, icon::CHECK, (inside.x + 8.0, mid), 16.0, t.text),
        Mode::Problem => icon::draw(p, icon::ALERT, (inside.x + 8.0, mid), 16.0, t.text),
    }
    let x = inside.x + first + BETWEEN;
    if let Some(heard) = &heard {
        p.rich(heard, x, mid - heard.height() * 0.5, &[t.text, t.text_faint], t.code_bg);
    } else if let Some(told) = &told {
        let ink = if sounds { t.text_muted } else { t.text };
        p.text(told, x, rect.y + (height - told.height()) * 0.5, ink);
    }
    p.set_clip(clip);
    wide
}

/// How loud it was, the newest at the right of `area`, the next bar `moving` (`0..=1`) on its way in.
fn sound(p: &mut Painter, area: Rect, levels: &[f32], moving: f32) {
    let t = p.theme;
    let clip = p.push_clip(area.intersect(p.clip()));
    let (mid, shown) = (area.y + area.h * 0.5, (area.w / BAR_STEP) as usize + 2);
    for back in 0..shown {
        let x = area.right() - BAR_W - (back as f32 + moving - 1.0) * BAR_STEP;
        let level = levels.len().checked_sub(back + 1).map_or(0.0, |at| levels[at]);
        let h = BAR_W + level.clamp(0.0, 1.0) * (area.h - BAR_W);
        // It comes from the dark at the left.
        let edge = ((x - area.x) / 22.0).clamp(0.0, 1.0);
        let ink = mix(t.text_faint, t.text, (level * 1.6).min(1.0));
        p.rect(Rect::new(x, mid - h * 0.5, BAR_W, h), fade(ink, edge), BAR_W * 0.5);
    }
    p.set_clip(clip);
}

/// Dots along `area` with a light going over them: somebody works on what was said. `time` is how far the
/// light is, `0..=1`, again and again.
fn working(p: &mut Painter, area: Rect, time: f32) {
    let t = p.theme;
    let (mid, shown) = (area.y + area.h * 0.5, (area.w / BAR_STEP) as usize);
    let light = time * 1.5 - 0.25;
    for at in 0..shown {
        let x = area.x + at as f32 * BAR_STEP + (BAR_STEP - BAR_W) * 0.5;
        let near = 1.0 - (((x - area.x) / area.w - light).abs() / 0.22).min(1.0);
        let ink = mix(t.text_faint, t.text, near * near);
        p.rect(Rect::new(x, mid - BAR_W * 0.5, BAR_W, BAR_W), ink, BAR_W * 0.5);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Scheme;

    fn painted(work: impl FnOnce(&mut Painter)) {
        let fonts = Fonts::load();
        let (mut atlas, mut images, mut out) = (GlyphAtlas::default(), ImageAtlas::default(), Vec::new());
        let canvas = Rect::new(0.0, 0.0, CANVAS.0, CANVAS.1);
        let palette = *Scheme::from_key(None).palette();
        let mut painter = Painter::new(&fonts, (&mut atlas, &mut images), &mut out, 1.0, canvas, &palette);
        work(&mut painter);
    }

    #[test]
    fn the_end_of_what_was_heard_is_what_shows() {
        painted(|p| {
            let long = "word ".repeat(400);
            let layout = words(p, &long, " and the newest", 300.0).expect("words");
            assert!(layout.width() <= 300.0, "{} wide", layout.width());
            assert!(words(p, "", "   ", 300.0).is_none());
            // One word wider than everything is shown rather than nothing.
            let one = "a".repeat(90);
            assert!(words(p, &one, "", 40.0).is_some());
            // Letters of more than one byte are cut between, never inside.
            let wide = "ééé ".repeat(200);
            assert!(words(p, "", &wide, 200.0).is_some());
        });
    }

    #[test]
    fn a_pill_is_as_wide_as_what_it_holds_and_never_wider_than_its_picture() {
        painted(|p| {
            let canvas = Rect::new(0.0, 0.0, CANVAS.0, CANVAS.1);
            let quiet = draw(p, &Pill::default(), canvas, 0.0);
            let heard = Pill { sure: "These are a few words".into(), ..Pill::default() };
            let talking = draw(p, &heard, canvas, 0.0);
            let much = Pill { guess: "word ".repeat(300), ..Pill::default() };
            let full = draw(p, &much, canvas, 0.0);
            assert!(quiet < talking && talking < full, "{quiet} {talking} {full}");
            assert!(full <= CANVAS.0 - 56.0, "{full}");
            let narrow = Rect::new(0.0, 0.0, 240.0, CANVAS.1);
            assert!(draw(p, &much, narrow, 0.0) <= 240.0 - 56.0);
        });
    }
}
