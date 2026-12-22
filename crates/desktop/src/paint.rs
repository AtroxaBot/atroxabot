//! Immediate-mode drawing API on top of [`Instance`]s.

use crate::gpu::Instance;
use crate::image::{ImageAtlas, ImageKey, Lookup, MAX_WHOLE};
use crate::logo::{Logo, Picture};
use crate::text::{Align, Fonts, GlyphAtlas, Style, TextLayout};
use crate::theme::Palette;

/// Straight-alpha sRGB colour.
pub type Color = [f32; 4];

/// Opaque colour from `0xRRGGBB`.
#[must_use]
pub const fn hex(rgb: u32) -> Color {
    hexa(rgb, 1.0)
}

/// Colour from `0xRRGGBB` with alpha.
#[must_use]
pub const fn hexa(rgb: u32, alpha: f32) -> Color {
    [((rgb >> 16) & 0xff) as f32 / 255.0, ((rgb >> 8) & 0xff) as f32 / 255.0, (rgb & 0xff) as f32 / 255.0, alpha]
}

/// `color` with its alpha multiplied by `factor`.
#[must_use]
pub fn fade(color: Color, factor: f32) -> Color {
    [color[0], color[1], color[2], color[3] * factor]
}

/// Linear interpolation between two colours.
#[must_use]
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// Axis-aligned rectangle in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub w: f32,
    /// Height.
    pub h: f32,
}

impl Rect {
    /// Creates a rectangle.
    #[must_use]
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// Right edge.
    #[must_use]
    pub fn right(self) -> f32 {
        self.x + self.w
    }

    /// The same, `by` smaller at every side.
    #[must_use]
    pub fn inset(self, by: f32) -> Self {
        Self::new(self.x + by, self.y + by, self.w - 2.0 * by, self.h - 2.0 * by)
    }

    /// Bottom edge.
    #[must_use]
    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    /// Whether the point lies inside.
    #[must_use]
    pub fn contains(self, (x, y): (f32, f32)) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// Overlapping area of two rectangles (empty if disjoint).
    #[must_use]
    pub fn intersect(self, other: Self) -> Self {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        Self::new(
            x,
            y,
            (self.right().min(other.right()) - x).max(0.0),
            (self.bottom().min(other.bottom()) - y).max(0.0),
        )
    }
}

/// Primitive kinds understood by the shader.
const KIND_SHAPE: f32 = 0.0;
const KIND_GLYPH: f32 = 1.0;
const KIND_IMAGE: f32 = 2.0;
const KIND_GRADIENT: f32 = 3.0;
const KIND_ARC: f32 = 4.0;
const KIND_LINE: f32 = 5.0;
const KIND_SLICE: f32 = 6.0;
const KIND_OPENED: f32 = 7.0;

/// Records draw calls for one frame.
pub struct Painter<'a> {
    /// Fonts used for layout.
    pub fonts: &'a Fonts,
    atlas: &'a mut GlyphAtlas,
    images: &'a mut ImageAtlas,
    out: &'a mut Vec<Instance>,
    /// Physical pixels per logical pixel.
    pub scale: f32,
    clip: Rect,
    /// Colours of the active scheme.
    pub theme: Palette,
    /// Set when the glyph atlas ran out of space mid-frame.
    pub atlas_full: bool,
}

/// A whole image that is ready to be drawn ([`Painter::whole`]).
#[derive(Clone, Copy, Debug)]
pub struct Whole {
    /// Where it is in the atlas, in texels.
    uv: [f32; 4],
    /// Where it lies, texel for pixel, in logical pixels.
    pub rect: Rect,
    /// Its size in pixels.
    pub pixels: (u32, u32),
    /// That is the image's own size: it was not made smaller.
    pub own: bool,
}

impl<'a> Painter<'a> {
    /// Starts a frame covering `viewport`.
    pub fn new(
        fonts: &'a Fonts,
        (atlas, images): (&'a mut GlyphAtlas, &'a mut ImageAtlas),
        out: &'a mut Vec<Instance>,
        scale: f32,
        viewport: Rect,
        theme: &Palette,
    ) -> Self {
        out.clear();
        atlas.next_frame();
        images.next_frame();
        Self { fonts, atlas, images, out, scale, clip: viewport, theme: *theme, atlas_full: false }
    }

    /// Draws the image file at `path` scaled to cover `rect` (cropping the
    /// overflow) with rounded corners. Until its thumbnail is decoded, one
    /// of another size and the same proportions stands in, stretched, if
    /// there is one; otherwise, or if it cannot be decoded, nothing is drawn
    /// and the result says why.
    pub fn image(&mut self, path: &str, rect: Rect, radius: f32) -> Lookup {
        // Don't decode what is scrolled out of view.
        if self.clip.intersect(rect).w <= 0.0 || self.clip.intersect(rect).h <= 0.0 {
            return Lookup::Loading;
        }
        let s = self.scale;
        let (left, top) = ((rect.x * s).round(), (rect.y * s).round());
        // The size alone decides the key: scrolling must not re-decode.
        let (width, height) = ((rect.w * s).round(), (rect.h * s).round());
        let (w, h) = (width.max(1.0) as u32, height.max(1.0) as u32);
        let key = ImageKey { path: path.to_owned(), w, h, whole: false };
        let lookup = self.images.lookup(&key);
        let uv = match lookup {
            Lookup::Ready(uv) => Some(uv),
            Lookup::Loading => self.images.stand_in(&key),
            Lookup::Failed => None,
        };
        if let Some(uv) = uv {
            // Exactly the thumbnail's pixels, so texels map one to one (a stand-in is stretched to them).
            self.push(
                Rect::new(left / s, top / s, width / s, height / s),
                [1.0; 4],
                [1.0; 4],
                [radius, 0.0, 0.0, KIND_IMAGE],
                uv,
            );
        }
        lookup
    }

    /// The whole image at `path`, as large as fits `rect` and never larger than it is, in the middle of it:
    /// to be drawn there, or larger ([`Painter::draw_whole`]).
    ///
    /// # Errors
    /// [`Lookup::Loading`] or [`Lookup::Failed`]: there is nothing to draw (yet).
    pub fn whole(&mut self, path: &str, rect: Rect) -> Result<Whole, Lookup> {
        /// The box is asked for in steps, so a window being resized does not decode at every size.
        const STEP: f32 = 32.0;
        let s = self.scale;
        let side = |length: f32, most: u32| ((length * s / STEP).floor() * STEP).clamp(STEP, most as f32) as u32;
        let key =
            ImageKey { path: path.to_owned(), w: side(rect.w, MAX_WHOLE.0), h: side(rect.h, MAX_WHOLE.1), whole: true };
        match self.images.lookup(&key) {
            Lookup::Ready(uv) => {
                // Exactly the picture's pixels, so texels map one to one.
                let left = ((rect.x + rect.w * 0.5) * s - uv[2] * 0.5).round();
                let top = ((rect.y + rect.h * 0.5) * s - uv[3] * 0.5).round();
                let rect = Rect::new(left / s, top / s, uv[2] / s, uv[3] / s);
                let pixels = (uv[2] as u32, uv[3] as u32);
                // Smaller than its box both ways, nothing held it back but its own size.
                Ok(Whole { uv, rect, pixels, own: pixels.0 < key.w && pixels.1 < key.h })
            }
            other => Err(other),
        }
    }

    /// Draws `whole` in `at`, over `backing` (which shows where the image is
    /// transparent) with corners rounded by `radius`.
    pub fn draw_whole(&mut self, whole: &Whole, at: Rect, radius: f32, backing: Color) {
        self.rect(at, backing, radius);
        let mut uv = whole.uv;
        // Stretched, it is filtered: half a texel in, so that nothing beside it in the atlas shows.
        if at.w > whole.rect.w + 0.5 {
            uv = [uv[0] + 0.5, uv[1] + 0.5, (uv[2] - 1.0).max(0.5), (uv[3] - 1.0).max(0.5)];
        }
        self.push(at, [1.0; 4], [1.0; 4], [radius, 0.0, 0.0, KIND_IMAGE], uv);
    }

    /// How many pixels the image at `path` has, once it can be drawn from all of them
    /// ([`Painter::draw_opened`]). One picture at a time, and for as long as every frame asks.
    pub fn opened(&mut self, path: &str) -> Option<(u32, u32)> {
        self.images.opened(path)
    }

    /// Draws the picture [`Painter::opened`] told of in `rect`, over `backing` with corners rounded by `radius`.
    pub fn draw_opened(&mut self, rect: Rect, radius: f32, backing: Color) {
        self.rect(rect, backing, radius);
        self.push(rect, [1.0; 4], [1.0; 4], [radius, 0.0, 0.0, KIND_OPENED], [0.0; 4]);
    }

    /// Draws the image at `path` as a soft wash over `rect` (its corners
    /// rounded by `radius`): a thumbnail a few pixels across, stretched so
    /// the GPU's filtering blurs it, faded to `alpha`. One quad, so a
    /// backdrop costs nothing per frame.
    pub fn backdrop(&mut self, path: &str, rect: Rect, radius: f32, alpha: f32) -> Lookup {
        const SIDE: f32 = 24.0;
        let (w, h) = if rect.w >= rect.h {
            (SIDE, (SIDE * rect.h / rect.w).max(2.0))
        } else {
            ((SIDE * rect.w / rect.h).max(2.0), SIDE)
        };
        let key = ImageKey { path: path.to_owned(), w: w.round() as u32, h: h.round() as u32, whole: false };
        let lookup = self.images.lookup(&key);
        if let Lookup::Ready(uv) = lookup {
            // Inset half a texel, so filtering never reaches the atlas's
            // neighbouring images.
            let uv = [uv[0] + 0.5, uv[1] + 0.5, uv[2] - 1.0, uv[3] - 1.0];
            self.push(rect, [1.0, 1.0, 1.0, alpha], [1.0; 4], [radius, 0.0, 0.0, KIND_IMAGE], uv);
        }
        lookup
    }

    /// Restricts subsequent drawing to `rect` (intersected with the current
    /// clip) and returns the previous clip for [`Painter::set_clip`].
    pub fn push_clip(&mut self, rect: Rect) -> Rect {
        let clip = self.clip.intersect(rect);
        std::mem::replace(&mut self.clip, clip)
    }

    /// The current clip rectangle.
    #[must_use]
    pub fn clip(&self) -> Rect {
        self.clip
    }

    /// Restores a clip returned by [`Painter::push_clip`].
    pub fn set_clip(&mut self, clip: Rect) {
        self.clip = clip;
    }

    fn push(&mut self, rect: Rect, color: Color, color2: Color, params: [f32; 4], uv: [f32; 4]) {
        let c = self.clip;
        // Cheap CPU cull; the shader clips exactly. Pad for blur falloff.
        let pad = params[2] + 1.0;
        if rect.right() + pad < c.x
            || rect.x - pad > c.right()
            || rect.bottom() + pad < c.y
            || rect.y - pad > c.bottom()
        {
            return;
        }
        self.out.push(Instance {
            rect: [rect.x, rect.y, rect.w, rect.h],
            clip: [c.x, c.y, c.right(), c.bottom()],
            color,
            color2,
            uv,
            params,
        });
    }

    /// Filled rounded rectangle.
    pub fn rect(&mut self, rect: Rect, color: Color, radius: f32) {
        self.push(rect, color, color, [radius, 0.0, 0.0, KIND_SHAPE], [0.0; 4]);
    }

    /// Rounded rectangle with an inner border.
    pub fn bordered(&mut self, rect: Rect, fill: Color, radius: f32, border: f32, border_color: Color) {
        self.push(rect, fill, border_color, [radius, border, 0.0, KIND_SHAPE], [0.0; 4]);
    }

    /// Rounded rectangle shading from `top` to `bottom`, e.g. content
    /// fading out at a scroll edge.
    pub fn gradient(&mut self, rect: Rect, top: Color, bottom: Color, radius: f32) {
        self.push(rect, top, bottom, [radius, 0.0, 0.0, KIND_GRADIENT], [0.0; 4]);
    }

    /// A card that floats, lit from above: its edge is `top` there and fades to `foot`. The fill is drawn
    /// over the edge, so it must be opaque.
    pub fn raised(&mut self, rect: Rect, fill: Color, radius: f32, (top, foot): (Color, Color)) {
        self.gradient(rect, top, foot, radius);
        self.rect(rect.inset(1.0), fill, radius - 1.0);
    }

    /// A sheet that lies on the window beside the conversation's canvas ([`Palette::sheet`]): its ground and,
    /// where the theme is dark, the same soft shadow. No edge is drawn around it.
    pub fn sheet(&mut self, rect: Rect) {
        let t = self.theme;
        let radius = crate::theme::CANVAS_RADIUS;
        if !t.is_light() {
            let lifted = Rect::new(rect.x, rect.y + 2.0, rect.w, rect.h);
            self.shadow_under(lifted, fade(t.shadow, 0.35), radius, 18.0, (rect, radius, t.sheet));
        }
        self.rect(rect, t.sheet, radius);
    }

    /// Something to press, in `color` and lit from above: a lighter upper edge, a face that shades down, and
    /// a little of its colour on what it stands on. `hover` (0 to 1) lights it further.
    pub fn pressable(&mut self, rect: Rect, color: Color, radius: f32, hover: f32) {
        let (white, black) = (hex(0xFF_FFFF), hex(0x00_0000));
        let cast = Rect::new(rect.x + 1.0, rect.y + 3.0, rect.w - 2.0, rect.h - 2.0);
        self.shadow(cast, fade(color, 0.20 + 0.14 * hover), radius, 9.0);
        self.gradient(rect, mix(color, white, 0.34), mix(color, black, 0.12), radius);
        let lift = 0.07 * hover;
        self.gradient(
            rect.inset(1.0),
            mix(color, white, 0.13 + lift),
            mix(color, black, 0.04 - lift * 0.5),
            radius - 1.0,
        );
    }

    /// Where the drawing is: what is drawn from here on can be put under ([`Painter::under`]) or faded as
    /// one ([`Painter::fade_since`]).
    #[must_use]
    pub fn here(&self) -> usize {
        self.out.len()
    }

    /// Draws with `draw` under all that was drawn since `since` ([`Painter::here`]): the ground of something
    /// whose size is known only once it is drawn.
    pub fn under(&mut self, since: usize, draw: impl FnOnce(&mut Self)) {
        let end = self.out.len();
        draw(self);
        let added = self.out.len() - end;
        if let Some(above) = self.out.get_mut(since..) {
            above.rotate_right(added);
        }
    }

    /// Fades all that was drawn since `since` ([`Painter::here`]) to `alpha` of what it was: a group that
    /// comes or goes.
    pub fn fade_since(&mut self, since: usize, alpha: f32) {
        if alpha >= 1.0 {
            return;
        }
        for quad in self.out.iter_mut().skip(since) {
            quad.color[3] *= alpha;
            // Of the others, the second colour's place carries angles or points.
            if quad.params[3] <= KIND_GRADIENT {
                quad.color2[3] *= alpha;
            }
        }
    }

    /// Cuts all that was drawn since `since` ([`Painter::here`]) to `rect`, whose size was not known then.
    pub fn clip_since(&mut self, since: usize, rect: Rect) {
        for quad in self.out.iter_mut().skip(since) {
            let [left, top, right, bottom] = quad.clip;
            quad.clip = [left.max(rect.x), top.max(rect.y), right.min(rect.right()), bottom.min(rect.bottom())];
        }
    }

    /// Moves all that was drawn since `since` ([`Painter::here`]) down by `by`, under the clip it was drawn
    /// with: a group that slides in. `by` is taken to whole pixels, so letters stay sharp.
    pub fn slide_since(&mut self, since: usize, by: f32) {
        let by = (by * self.scale).round() / self.scale;
        if by == 0.0 {
            return;
        }
        for quad in self.out.iter_mut().skip(since) {
            quad.rect[1] += by;
            // A line's ends, and a slice's corners and middle.
            if quad.params[3] == KIND_LINE || quad.params[3] == KIND_SLICE {
                quad.color2[1] += by;
                quad.color2[3] += by;
            }
            if quad.params[3] == KIND_SLICE {
                quad.params[1] += by;
            }
        }
    }

    /// A sector of a ring around `center`, `radius` to its outer edge and
    /// `thickness` wide: from `start` over `sweep`, both in turns (1 is the
    /// whole ring), clockwise from the top. `gap` logical pixels are cut
    /// off each of its ends, so that two sectors that meet part by a
    /// straight gap twice that wide. The parts of a ring chart.
    pub fn arc(
        &mut self,
        center: (f32, f32),
        (radius, thickness): (f32, f32),
        (start, sweep): (f32, f32),
        gap: f32,
        color: Color,
    ) {
        if sweep <= 0.0 || radius <= 0.0 {
            return;
        }
        let rect = Rect::new(center.0 - radius, center.1 - radius, 2.0 * radius, 2.0 * radius);
        let turn = std::f32::consts::TAU;
        // The second colour's place carries the angles: a sector has one colour.
        let angles = [start * turn, sweep.min(1.0) * turn, 0.0, 0.0];
        self.push(rect, color, angles, [thickness, gap.max(0.0), 0.0, KIND_ARC], [0.0; 4]);
    }

    /// A straight line from `a` to `b`, `width` wide, with round ends: one of no length is a dot.
    /// Lines that meet at a point join round, so a bent line is its stretches drawn one by one.
    pub fn line(&mut self, a: (f32, f32), b: (f32, f32), width: f32, color: Color) {
        let half = width.max(0.0) * 0.5;
        let (left, top) = (a.0.min(b.0) - half, a.1.min(b.1) - half);
        let rect = Rect::new(left, top, a.0.max(b.0) + half - left, a.1.max(b.1) + half - top);
        // The second colour's place carries the two ends: a line has one colour.
        self.push(rect, color, [a.0, a.1, b.0, b.1], [half, 0.0, 0.0, KIND_LINE], [0.0; 4]);
    }

    /// A filled shape through `points`, which must bulge outward everywhere (a triangle, a
    /// diamond, a circle cut into corners): a slice from each of its edges to its middle. The
    /// slices overlap a hair where they meet, so `color` must be opaque: mix it with what it lies
    /// on rather than fade it.
    pub fn convex(&mut self, points: &[(f32, f32)], color: Color) {
        if points.len() < 3 {
            return;
        }
        let count = points.len() as f32;
        let middle = points.iter().fold((0.0, 0.0), |sum, point| (sum.0 + point.0 / count, sum.1 + point.1 / count));
        for (index, a) in points.iter().enumerate() {
            let b = points[(index + 1) % points.len()];
            // A slice of no area has no side its middle is on.
            if ((b.0 - a.0) * (middle.1 - a.1) - (b.1 - a.1) * (middle.0 - a.0)).abs() < 0.01 {
                continue;
            }
            let (left, top) = (a.0.min(b.0).min(middle.0), a.1.min(b.1).min(middle.1));
            let (right, bottom) = (a.0.max(b.0).max(middle.0), a.1.max(b.1).max(middle.1));
            let rect = Rect::new(left, top, right - left, bottom - top);
            self.push(rect, color, [a.0, a.1, b.0, b.1], [middle.0, middle.1, 0.0, KIND_SLICE], [0.0; 4]);
        }
    }

    /// Soft shadow or glow: `rect` blurred by `blur` logical pixels.
    pub fn shadow(&mut self, rect: Rect, color: Color, radius: f32, blur: f32) {
        self.push(rect, color, color, [radius, 0.0, blur.max(0.01), KIND_SHAPE], [0.0; 4]);
    }

    /// The soft shadow of something opaque that is drawn right after it: `rect` blurred by `blur`,
    /// of which only what shows around `cover` is drawn (the opaque thing: where it is, how round
    /// its corners are, and what it is filled with). Nearly all of a large surface's shadow lies
    /// under the surface, and shading that for nothing costs the GPU as much as the surface does.
    /// Under a fill that lets anything through, the whole shadow is drawn.
    pub fn shadow_under(&mut self, rect: Rect, color: Color, radius: f32, blur: f32, cover: (Rect, f32, Color)) {
        let (cover, cover_radius, fill) = cover;
        // Well inside the cover's rounded corners and its border, and on whole pixels, so that the
        // strips around it share none.
        let inset = (cover_radius * 0.3).ceil() + 2.0;
        let s = self.scale;
        let snap = |v: f32| (v * s).round() / s;
        let (left, top) = (snap(cover.x + inset), snap(cover.y + inset));
        let (right, bottom) = (snap(cover.right() - inset), snap(cover.bottom() - inset));
        if fill[3] < 1.0 || right <= left || bottom <= top {
            self.shadow(rect, color, radius, blur);
            return;
        }
        let reach = blur + 2.0;
        let (x0, y0) = (rect.x - reach, rect.y - reach);
        let (x1, y1) = (rect.right() + reach, rect.bottom() + reach);
        let around = [
            Rect::new(x0, y0, x1 - x0, top - y0),
            Rect::new(x0, bottom, x1 - x0, y1 - bottom),
            Rect::new(x0, top, left - x0, bottom - top),
            Rect::new(right, top, x1 - right, bottom - top),
        ];
        let clip = self.clip;
        for strip in around {
            let shown = clip.intersect(strip);
            if strip.w > 0.0 && strip.h > 0.0 && shown.w > 0.0 && shown.h > 0.0 {
                self.clip = shown;
                self.shadow(rect, color, radius, blur);
            }
        }
        self.clip = clip;
    }

    /// Lays out text with this frame's scale.
    #[must_use]
    pub fn layout(&self, text: &str, style: Style, max_width: Option<f32>) -> TextLayout {
        self.atlas.label(self.fonts, text, style, max_width, self.scale)
    }

    /// Draws a laid-out block with its top-left at `(x, y)`.
    pub fn text(&mut self, layout: &TextLayout, x: f32, y: f32, color: Color) {
        self.text_aligned(layout, x, y, Align::Left, 0.0, color);
    }

    /// Draws a laid-out block, aligning each line inside `width`.
    pub fn text_aligned(&mut self, layout: &TextLayout, x: f32, y: f32, align: Align, width: f32, color: Color) {
        self.glyphs(layout, (x, y), (align, width), &[color]);
    }

    /// Draws a rich layout: run decorations first (code backgrounds,
    /// underlines, strike-throughs), then glyphs. A run's `ink` indexes
    /// `inks`; out-of-range slots use `inks[0]`. `code_bg` fills
    /// [`BACKGROUND`](crate::text::BACKGROUND) runs.
    pub fn rich(&mut self, layout: &TextLayout, x: f32, y: f32, inks: &[Color], code_bg: Color) {
        use crate::text::{BACKGROUND, STRIKE, UNDERLINE};
        for d in layout.decorations() {
            let ink = inks.get(usize::from(d.run.ink)).or(inks.first()).copied().unwrap_or([1.0; 4]);
            if d.run.decoration & BACKGROUND != 0 {
                let pad = (d.h * 0.12).round();
                self.rect(Rect::new(x + d.x - 3.0, y + d.y + pad, d.w + 6.0, d.h - 2.0 * pad), code_bg, 4.0);
            }
            if d.run.decoration & UNDERLINE != 0 {
                self.rect(Rect::new(x + d.x, y + d.y + d.baseline + 2.0, d.w, 1.0), fade(ink, 0.5), 0.0);
            }
            if d.run.decoration & STRIKE != 0 {
                self.rect(Rect::new(x + d.x, y + d.y + d.baseline * 0.68, d.w, 1.0), ink, 0.0);
            }
        }
        self.glyphs(layout, (x, y), (Align::Left, 0.0), inks);
    }

    fn glyphs(&mut self, layout: &TextLayout, origin: (f32, f32), align: (Align, f32), inks: &[Color]) {
        let clip = self.clip;
        let out = &mut *self.out;
        let fallback = inks.first().copied().unwrap_or([1.0; 4]);
        let ok =
            layout.place(self.fonts, self.atlas, origin, align, [clip.x, clip.y, clip.right(), clip.bottom()], |g| {
                let ink = inks.get(usize::from(g.ink)).copied().unwrap_or(fallback);
                // Emoji layers keep their own colours but follow the text's fade.
                let color = g.color.map_or(ink, |c| [c[0], c[1], c[2], c[3] * ink[3]]);
                out.push(Instance {
                    rect: g.rect,
                    clip: [clip.x, clip.y, clip.right(), clip.bottom()],
                    color,
                    color2: color,
                    uv: g.uv,
                    params: [0.0, 0.0, 0.0, KIND_GLYPH],
                });
            });
        self.atlas_full |= !ok;
    }

    /// Draws a platform's mark, `size` logical pixels square, centred on
    /// `center`, in `color`: rasterised from its outline at exactly this
    /// size and kept in the glyph atlas, like a letter.
    pub fn logo(&mut self, logo: Logo, center: (f32, f32), size: f32, color: Color) {
        let s = self.scale;
        let px = (size * s).round().max(1.0);
        let Some(entry) = self.atlas.mark((logo as u16, px.to_bits()), || logo.rasterize(px)) else {
            self.atlas_full = true;
            return;
        };
        if entry.w == 0 {
            return;
        }
        let (w, h) = (f32::from(entry.w), f32::from(entry.h));
        // The bitmap sits where its ink is within the square, measured from the square's bottom-left.
        let left = (center.0 * s - px * 0.5).round() + f32::from(entry.xmin);
        let top = (center.1 * s - px * 0.5).round() + px - f32::from(entry.ymin) - h;
        let clip = self.clip;
        self.out.push(Instance {
            rect: [left / s, top / s, w / s, h / s],
            clip: [clip.x, clip.y, clip.right(), clip.bottom()],
            color,
            color2: color,
            uv: [f32::from(entry.x), f32::from(entry.y), w, h],
            params: [0.0, 0.0, 0.0, KIND_GLYPH],
        });
    }

    /// Draws a platform's mark that is a picture, `size` logical pixels
    /// square, centred on `center`, in its own colours at `alpha`. It is
    /// there at once ([`ImageAtlas::carried`]), like a mark from an outline.
    pub fn mark(&mut self, picture: Picture, center: (f32, f32), size: f32, alpha: f32) {
        let s = self.scale;
        let px = (size * s).round().max(1.0);
        let (left, top) = ((center.0 * s - px * 0.5).round(), (center.1 * s - px * 0.5).round());
        let rect = Rect::new(left / s, top / s, px / s, px / s);
        // Don't decode what is scrolled out of view.
        if self.clip.intersect(rect).w <= 0.0 || self.clip.intersect(rect).h <= 0.0 {
            return;
        }
        let key = ImageKey { path: picture.key().to_owned(), w: px as u32, h: px as u32, whole: false };
        if let Some(uv) = self.images.carried(&key, picture.bytes()) {
            self.push(rect, [1.0, 1.0, 1.0, alpha], [1.0; 4], [0.0, 0.0, 0.0, KIND_IMAGE], uv);
        }
    }

    /// Lays out and draws a single line; returns its width.
    pub fn label(&mut self, text: &str, style: Style, x: f32, y: f32, color: Color) -> f32 {
        let layout = self.layout(text, style, None);
        self.text(&layout, x, y, color);
        layout.width()
    }

    /// Draws a single line centred in `rect`.
    pub fn label_centered(&mut self, text: &str, style: Style, rect: Rect, color: Color) {
        let layout = self.layout(text, style, None);
        let x = rect.x + (rect.w - layout.width()) * 0.5;
        let y = rect.y + (rect.h - layout.height()) * 0.5;
        self.text(&layout, x, y, color);
    }
}
