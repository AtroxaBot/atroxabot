//! Per-frame input state, animation bookkeeping and shared widgets.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use arboard::Clipboard;
use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::CursorIcon;

use crate::editor::Editor;
use crate::paint::{Color, Painter, Rect, fade, mix};
use crate::text::TextLayout;
use crate::theme;
use crate::tip::Tip;

/// Input and bookkeeping shared by every widget during a frame.
#[derive(Default)]
pub struct Ui {
    /// Mouse position in logical pixels.
    pub mouse: (f32, f32),
    /// Where the left button last went down.
    pub press_pos: (f32, f32),
    /// Left button held.
    pub down: bool,
    /// Left button went down this frame.
    pub pressed: bool,
    /// Clicks in the current burst: 1 single, 2 double, 3 triple…
    pub clicks: u32,
    /// When the last press happened (for click bursts).
    last_press: f32,
    /// Left button went up this frame.
    pub released: bool,
    /// Accumulated wheel movement in logical pixels; positive scrolls down.
    pub scroll: f32,
    /// Accumulated sideways wheel movement; positive scrolls right.
    pub scroll_x: f32,
    /// Keyboard modifiers.
    pub mods: ModifiersState,
    /// Seconds since the previous frame.
    pub dt: f32,
    /// Seconds since startup.
    pub time: f32,
    /// Moment of the last text edit, used to restart the caret blink.
    pub last_edit: f32,
    /// Whether the window has keyboard focus.
    pub focused: bool,
    /// Cursor requested by whatever the mouse is over.
    pub cursor: CursorIcon,
    /// An overlay covering this area swallows hover for widgets beneath it.
    pub blocker: Option<Rect>,
    /// Set when something is mid-animation and needs another frame.
    pub animating: bool,
    /// The system asks for less motion: what shows that something works holds still ([`Ui::motion`]).
    pub still: bool,
    /// A scroll bar holds the mouse (it is being dragged): nothing else is
    /// hovered or clicked until the button is let go.
    pub held: bool,
    /// Animated values with the frame they were last used in.
    anims: HashMap<u64, (f32, u64)>,
    /// Values on a spring with the frame they were last used in.
    springs: HashMap<u64, (Spring, u64)>,
    frame: u64,
    /// What the mouse rests on that has a tooltip, and since when.
    resting: Option<(u64, f32)>,
    /// Whether this frame drew something with a tooltip under the mouse.
    rested: bool,
    /// The tooltip to show over everything this frame, with what it is of.
    tip: Option<(u64, Rect, Tip)>,
}

/// How long the mouse rests on something before its tooltip shows, in seconds.
const TIP_DELAY: f32 = 0.45;

/// How long a spring takes to answer, in seconds: what moves is as good as there after this long, and wholly
/// a moment later. Quick enough that nothing is waited for.
const RESPONSE: f32 = 0.26;

/// A value on its way: where it is and how fast it goes. It is pulled to its target by a spring that is
/// damped exactly enough not to swing past it, so it sets off gently, is quickest in the middle and comes to
/// rest softly; sent somewhere else on its way, it turns without a jolt.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Spring {
    at: f32,
    speed: f32,
}

impl Spring {
    /// Where it is `dt` seconds later on its way to `target`: worked out exactly, so that a frame that took
    /// long lands where several short ones would have. Within `near` of the target it is there.
    fn step(&mut self, target: f32, dt: f32, near: f32) {
        let pull = std::f32::consts::TAU / RESPONSE;
        let (gap, left) = (self.at - target, (-pull * dt).exp());
        let turn = self.speed + pull * gap;
        self.at = target + (gap + turn * dt) * left;
        self.speed = (self.speed - pull * turn * dt) * left;
        if (self.at - target).abs() < near && self.speed.abs() < near * pull {
            *self = Self { at: target, speed: 0.0 };
        }
    }
}

impl Ui {
    /// Prepares for a new frame.
    pub fn begin(&mut self, dt: f32, time: f32) {
        self.dt = dt;
        self.time = time;
        self.cursor = CursorIcon::Default;
        self.animating = false;
        // The mouse left whatever had a tooltip: resting starts over.
        if !self.rested {
            self.resting = None;
        }
        (self.rested, self.tip) = (false, None);
        // Forget widgets that were not drawn last frame so the map stays small.
        let frame = self.frame;
        self.anims.retain(|_, (_, used)| *used == frame);
        self.springs.retain(|_, (_, used)| *used == frame);
        self.frame += 1;
    }

    /// Records a left-button press at the current mouse position, counting
    /// quick presses in the same spot as one burst (double/triple click).
    pub fn press(&mut self, now: f32) {
        let near = (self.mouse.0 - self.press_pos.0).abs() < 4.0 && (self.mouse.1 - self.press_pos.1).abs() < 4.0;
        self.clicks = if near && now - self.last_press < 0.4 { self.clicks + 1 } else { 1 };
        self.last_press = now;
        self.down = true;
        self.pressed = true;
        self.press_pos = self.mouse;
    }

    /// Clears one-shot input once a frame has consumed it.
    pub fn end(&mut self) {
        self.pressed = false;
        self.released = false;
        self.scroll = 0.0;
        self.scroll_x = 0.0;
        // Held through the frame the button went up in, so that release clicks nothing under it.
        if !self.down {
            self.held = false;
        }
    }

    /// Whether the mouse is over `rect` and not over an overlay.
    #[must_use]
    pub fn hovered(&self, rect: Rect) -> bool {
        rect.contains(self.mouse) && !self.held && !self.blocker.is_some_and(|b| b.contains(self.mouse))
    }

    /// Whether `rect` was clicked (pressed and released inside) this frame.
    #[must_use]
    pub fn clicked(&self, rect: Rect) -> bool {
        self.released && self.hovered(rect) && rect.contains(self.press_pos)
    }

    /// Eases the value stored under `id` towards `target` and returns it.
    pub fn anim(&mut self, id: u64, target: f32) -> f32 {
        self.ease(id, target, target)
    }

    /// The time that drives what moves by itself (a working agent's face, a spinner), or `None` when
    /// the system asks for less motion and it is drawn still.
    #[must_use]
    pub fn motion(&self) -> Option<f32> {
        (!self.still).then_some(self.time)
    }

    /// Eases from 0 to 1 from the first frame `id` is drawn in: something
    /// arriving fades in. Drawn again after a frame without it, it arrives
    /// again, so callers use it only for what is new.
    pub fn appear(&mut self, id: u64) -> f32 {
        self.ease(id, 1.0, 0.0)
    }

    /// Follows the value stored under `id` to `target` slowly, over about a second, and returns
    /// it: how far it still lags says that `target` just changed, for what should be noticed.
    pub fn drift(&mut self, id: u64, target: f32) -> f32 {
        self.ease_at(id, (target, target), 3.0)
    }

    /// The share (0 to 1) stored under `id`, on a spring to `target`: how far something is open, there or
    /// chosen. The first time it is at its target already.
    pub fn spring(&mut self, id: u64, target: f32) -> f32 {
        self.pull(id, (target, target), 0.002)
    }

    /// From 0 to 1 on a spring from the first frame `id` is drawn in ([`Ui::appear`], for what moves).
    pub fn arrive(&mut self, id: u64) -> f32 {
        self.pull(id, (1.0, 0.0), 0.002)
    }

    /// The place or length in logical pixels stored under `id`, on a spring to `target`: what changes places
    /// glides there. The first time it is there already.
    pub fn glide(&mut self, id: u64, target: f32) -> f32 {
        self.pull(id, (target, target), 0.2)
    }

    /// Puts what glides under `id` at `at`, where the user holds it: let go, it glides on from there.
    pub fn hold(&mut self, id: u64, at: f32) {
        self.springs.insert(id, (Spring { at, speed: 0.0 }, self.frame));
    }

    /// The colour stored under `id`, blending to `target` as the other one's is asked for.
    pub fn blend(&mut self, id: u64, target: Color) -> Color {
        std::array::from_fn(|at| self.pull(id.wrapping_add(at as u64), (target[at], target[at]), 0.002).clamp(0.0, 1.0))
    }

    /// Moves the value under `id` (starting at `initial`) towards `target` on its spring. With less motion
    /// asked for it is there at once.
    fn pull(&mut self, id: u64, (target, initial): (f32, f32), near: f32) -> f32 {
        let first = if self.still { target } else { initial };
        let (spring, used) = self.springs.entry(id).or_insert((Spring { at: first, speed: 0.0 }, self.frame));
        *used = self.frame;
        if self.still {
            *spring = Spring { at: target, speed: 0.0 };
        } else if *spring != (Spring { at: target, speed: 0.0 }) {
            spring.step(target, self.dt, near);
            self.animating = true;
        }
        spring.at
    }

    /// Eases the value under `id` (starting at `initial`) towards `target`.
    fn ease(&mut self, id: u64, target: f32, initial: f32) -> f32 {
        self.ease_at(id, (target, initial), 16.0)
    }

    /// Eases the value under `id` (starting at `initial`) towards `target`, `rate` times a second.
    fn ease_at(&mut self, id: u64, (target, initial): (f32, f32), rate: f32) -> f32 {
        let (value, used) = self.anims.entry(id).or_insert((initial, self.frame));
        *used = self.frame;
        let t = 1.0 - (-self.dt * rate).exp();
        *value += (target - *value) * t;
        if (target - *value).abs() < 0.002 {
            *value = target;
        } else {
            self.animating = true;
        }
        *value
    }

    /// Offers `tip` for `anchor` (under the key `key`): once the mouse has
    /// rested on it a moment, [`crate::tip::draw`] shows it over everything.
    pub fn tip(&mut self, key: u64, anchor: Rect, tip: impl FnOnce() -> Tip) {
        if !self.hovered(anchor) || self.down {
            return;
        }
        self.rested = true;
        let since = match self.resting {
            Some((rested, since)) if rested == key => since,
            _ => {
                self.resting = Some((key, self.time));
                self.time
            }
        };
        if self.time - since >= TIP_DELAY {
            self.tip = Some((key, anchor, tip()));
        }
    }

    /// Whether the tooltip of `key` shows this frame.
    #[must_use]
    pub fn tells(&self, key: u64) -> bool {
        self.tip.as_ref().is_some_and(|(shown, ..)| *shown == key)
    }

    /// The tooltip offered this frame, taken to be drawn: what it is of (its key and where it is),
    /// what it says, and for how many seconds it has shown.
    pub fn take_tip(&mut self) -> Option<(u64, Rect, Tip, f32)> {
        let (key, anchor, tip) = self.tip.take()?;
        let since = self.resting.map_or(0.0, |(_, since)| self.time - since - TIP_DELAY);
        Some((key, anchor, tip, since.max(0.0)))
    }

    /// Seconds until the tooltip the mouse rests on shows, if one is coming.
    #[must_use]
    pub fn next_tip(&self) -> Option<f32> {
        let (_, since) = self.resting?;
        let left = TIP_DELAY - (self.time - since);
        (left > 0.0).then_some(left)
    }

    /// Whether the caret should be drawn right now.
    #[must_use]
    pub fn caret_visible(&self) -> bool {
        self.focused && (self.time - self.last_edit).rem_euclid(1.0) < 0.55
    }

    /// Seconds until the caret blink state next flips.
    #[must_use]
    pub fn next_blink(&self) -> f32 {
        let phase = (self.time - self.last_edit).rem_euclid(1.0);
        if phase < 0.55 { 0.55 - phase } else { 1.0 - phase }
    }
}

/// Stable widget identity from any hashable key.
#[must_use]
pub fn id(key: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    key.hash(&mut h);
    h.finish()
}

/// Glyphs of the icon font ([`theme::icon`]), Lucide's, by name, and
/// [`icon::draw`] to draw one.
pub mod icon {
    use crate::paint::{Color, Painter};
    use crate::theme;

    /// Draws `glyph`, `size` pixels square, centred on `(cx, cy)`.
    pub fn draw(p: &mut Painter, glyph: char, (cx, cy): (f32, f32), size: f32, color: Color) {
        let mut bytes = [0; 4];
        let layout = p.layout(glyph.encode_utf8(&mut bytes), theme::icon(size), None);
        // Lucide draws an em up from the baseline, which the layout puts
        // 0.85 em down: the glyph's middle is 0.35 em below the top.
        p.text(&layout, (cx - layout.width() * 0.5).round(), (cy - size * 0.35).round(), color);
    }

    /// Arrow pointing up: send.
    pub const ARROW_UP: char = '\u{e04a}';
    /// Arrow pointing up and out: opens a page in the browser.
    pub const ARROW_OUT: char = '\u{e04d}';
    /// A brain: reasoning.
    pub const BRAIN: char = '\u{e3c6}';
    /// A tick.
    pub const CHECK: char = '\u{e06c}';
    /// Chevron pointing down.
    pub const CHEVRON_DOWN: char = '\u{e06d}';
    /// Chevron pointing left: back.
    pub const CHEVRON_LEFT: char = '\u{e06e}';
    /// Chevron pointing up: the one before.
    pub const CHEVRON_UP: char = '\u{e070}';
    /// Chevron pointing right.
    pub const CHEVRON_RIGHT: char = '\u{e06f}';
    /// A pen on a square: edit.
    pub const PEN: char = '\u{e172}';
    /// A bin: delete.
    pub const TRASH: char = '\u{e18e}';
    /// Two sheets: copy.
    pub const COPY: char = '\u{e09e}';
    /// Two arrows apart, corner to corner: open it large.
    pub const ENLARGE: char = '\u{e113}';
    /// A glass with a plus: larger.
    pub const ZOOM_IN: char = '\u{e1b6}';
    /// A glass with a minus: smaller.
    pub const ZOOM_OUT: char = '\u{e1b7}';
    /// Four corners: all of it, as large as fits.
    pub const FIT: char = '\u{e257}';
    /// A globe: the web.
    pub const GLOBE: char = '\u{e0e8}';
    /// A box over two others: the lead, and what it steers.
    pub const LEAD: char = '\u{e125}';
    /// A paper plane: a message on its way.
    pub const SEND: char = '\u{e152}';
    /// A plus: new.
    pub const PLUS: char = '\u{e13d}';
    /// A magnifier: search.
    pub const SEARCH: char = '\u{e151}';
    /// A cog: settings.
    pub const SETTINGS: char = '\u{e154}';
    /// A cross: close.
    pub const X: char = '\u{e1b2}';
    /// A picture.
    pub const IMAGE: char = '\u{e0f6}';
    /// An eye: looking only.
    pub const EYE: char = '\u{e0ba}';
    /// Kept off the screen.
    pub const EYE_OFF: char = '\u{e0bb}';
    /// A server.
    pub const SERVER: char = '\u{e153}';
    /// A key: an API key.
    pub const KEY: char = '\u{e0fd}';
    /// Arrows in a circle: ask again.
    pub const REFRESH: char = '\u{e145}';
    /// A chain link: an address.
    pub const LINK: char = '\u{e102}';
    /// A clock run back.
    pub const HISTORY: char = '\u{e1f5}';
    /// A handset: start a call.
    pub const PHONE: char = '\u{e133}';
    /// A struck handset: end the call.
    pub const PHONE_OFF: char = '\u{e138}';
    /// A microphone.
    pub const MIC: char = '\u{e118}';
    /// A struck microphone: muted.
    pub const MIC_OFF: char = '\u{e119}';
    /// A prompt: a command.
    pub const TERMINAL: char = '\u{e181}';
    /// A page of text: a file.
    pub const FILE: char = '\u{e0cc}';
    /// A folder.
    pub const FOLDER: char = '\u{e0d7}';
    /// A robot: a helper agent.
    pub const BOT: char = '\u{e1bb}';
    /// A person: the user.
    pub const USER: char = '\u{e19f}';
    /// Sparkles: the model.
    pub const SPARKLES: char = '\u{e412}';
    /// A shield: an approval.
    pub const SHIELD: char = '\u{e158}';
    /// A bolt: autonomy.
    pub const ZAP: char = '\u{e1b4}';
    /// A plug: connections.
    pub const PLUG: char = '\u{e37f}';
    /// Sound bars: voice.
    pub const AUDIO: char = '\u{e55a}';
    /// A list.
    pub const LIST: char = '\u{e106}';
    /// A wrench: a tool.
    pub const WRENCH: char = '\u{e1b1}';
    /// A circled exclamation mark: a problem.
    pub const ALERT: char = '\u{e077}';
    /// A slash in a square: a command.
    pub const SLASH: char = '\u{e174}';
    /// A paperclip: attach files.
    pub const PAPERCLIP: char = '\u{e12d}';
    /// A panel at the right: the side panel.
    pub const PANEL: char = '\u{e431}';
    /// A bar chart: statistics.
    pub const CHART: char = '\u{e2a3}';
    /// A branch: git.
    pub const BRANCH: char = '\u{e0e2}';
    /// A dot on a line: a commit.
    pub const COMMIT: char = '\u{e0e3}';
    /// A line that parts in two: fork a conversation.
    pub const FORK: char = '\u{e28d}';
    /// A bell: notifications.
    pub const BELL: char = '\u{e059}';
    /// A circled question mark: a question.
    pub const QUESTION: char = '\u{e082}';
    /// A gauge: a limit.
    pub const GAUGE: char = '\u{e1bf}';
    /// A loudspeaker: sound.
    pub const VOLUME: char = '\u{e1ab}';
    /// An hourglass: how long something takes.
    pub const HOURGLASS: char = '\u{e296}';
    /// A window: the app's own.
    pub const APP_WINDOW: char = '\u{e426}';
    /// A cup of coffee: stay awake.
    pub const COFFEE: char = '\u{e096}';
    /// A screen: what is on it.
    pub const MONITOR: char = '\u{e11d}';
    /// A pull request, open.
    pub const PULL: char = '\u{e0e5}';
    /// A pull request, a draft.
    pub const PULL_DRAFT: char = '\u{e35b}';
    /// A pull request, closed.
    pub const PULL_CLOSED: char = '\u{e35a}';
    /// Two branches merging: a merged pull request.
    pub const MERGE: char = '\u{e0e4}';
    /// A route: a gateway to many models.
    pub const ROUTE: char = '\u{e53e}';
    /// A hexagon: a model maker's own API.
    pub const HEXAGON: char = '\u{e0f3}';
    /// A speech bubble: a session.
    pub const MESSAGE: char = '\u{e117}';
    /// A keyboard: keys to press.
    pub const KEYBOARD: char = '\u{e284}';
    /// Two scripts: the language spoken.
    pub const LANGUAGES: char = '\u{e0fe}';
    /// A letter: what is typed.
    pub const TYPE: char = '\u{e198}';
    /// The space bar.
    pub const SPACE: char = '\u{e3dd}';
    /// An eraser: what is left out.
    pub const ERASER: char = '\u{e28f}';
    /// An arrow down and back to the left: a new line.
    pub const NEW_LINE: char = '\u{e0a1}';
    /// A speaker with one wave: sound that is lowered.
    pub const VOLUME_LOW: char = '\u{e1aa}';
    /// A stopwatch: for how long.
    pub const TIMER: char = '\u{e1e0}';
    /// A chip: the processor.
    pub const CPU: char = '\u{e0a9}';
    /// Two bars: pause.
    pub const PAUSE: char = '\u{e12e}';
    /// A padlock: held in place.
    pub const LOCK: char = '\u{e10b}';
    /// A book: words of one's own.
    pub const BOOK: char = '\u{e05e}';
}

/// A square ghost button showing `glyph`, faint until hovered. Returns
/// whether it was clicked.
pub fn icon_button(p: &mut Painter, ui: &mut Ui, rect: Rect, glyph: char, enabled: bool) -> bool {
    let t = p.theme;
    let hovered = enabled && ui.hovered(rect);
    let hover = ui.anim(id(("icon-button", rect.x.to_bits(), rect.y.to_bits())), f32::from(u8::from(hovered)));
    p.rect(rect, fade(t.hover, hover), theme::RADIUS_SM);
    let color = if enabled { mix(t.text_muted, t.text, hover) } else { fade(t.text_faint, 0.6) };
    icon::draw(p, glyph, (rect.x + rect.w * 0.5, rect.y + rect.h * 0.5), 15.0, color);
    if hovered {
        ui.cursor = CursorIcon::Pointer;
    }
    hovered && ui.clicked(rect)
}

/// Visual weight of a button.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonStyle {
    /// Accent-filled call to action.
    Primary,
    /// Outlined neutral.
    Secondary,
    /// Text only until hovered.
    Ghost,
    /// Outlined in the danger colour, for destructive actions.
    Danger,
}

/// Draws a button and returns whether it was clicked.
pub fn button(p: &mut Painter, ui: &mut Ui, rect: Rect, label: &str, style: ButtonStyle, enabled: bool) -> bool {
    let t = p.theme;
    let hovered = enabled && ui.hovered(rect);
    let hover = ui.anim(id((label, "button", rect.x.to_bits(), rect.y.to_bits())), f32::from(u8::from(hovered)));
    let radius = theme::RADIUS_SM;
    let text_color = match style {
        _ if !enabled => t.text_faint,
        ButtonStyle::Primary => t.on_accent,
        ButtonStyle::Secondary => t.text,
        ButtonStyle::Ghost => mix(t.text_muted, t.text, hover),
        ButtonStyle::Danger => t.danger,
    };
    match style {
        ButtonStyle::Primary if enabled => p.pressable(rect, t.accent, radius, hover),
        ButtonStyle::Primary => p.rect(rect, t.hover, radius),
        ButtonStyle::Secondary => p.bordered(rect, mix(t.surface, t.hover, hover), radius, 1.0, t.border_strong),
        ButtonStyle::Ghost => p.rect(rect, fade(t.hover, hover), radius),
        ButtonStyle::Danger => {
            p.bordered(rect, fade(t.danger, 0.1 * hover), radius, 1.0, fade(t.danger, 0.45 + 0.3 * hover));
        }
    }
    p.label_centered(label, theme::LABEL, rect, text_color);
    if hovered {
        ui.cursor = CursorIcon::Pointer;
    }
    enabled && ui.clicked(rect)
}

/// Opens the clipboard lazily; `None` when the platform has none.
fn clipboard(slot: &mut Option<Clipboard>) -> Option<&mut Clipboard> {
    if slot.is_none() {
        *slot = Clipboard::new().ok();
    }
    slot.as_mut()
}

/// Copies `text` to the system clipboard, ignoring failures. Nothing to copy (Ctrl+C in a field with
/// nothing selected) leaves the clipboard what it holds.
pub fn copy(slot: &mut Option<Clipboard>, text: &str) {
    if !text.is_empty()
        && let Some(cb) = clipboard(slot)
    {
        let _ = cb.set_text(text);
    }
}

/// How fast a view scrolls while a drag that marks text is held past its edge: points a second for
/// each point the mouse is past it. Every box that scrolls (the conversation, a code block, a field,
/// the message box) goes at this speed.
pub const DRAG_SCROLL: f32 = 14.0;

/// How far `at` is past the stretch `from..to`: negative before it, positive after it, 0 within.
#[must_use]
pub fn past(at: f32, from: f32, to: f32) -> f32 {
    (at - to).max(0.0) - (from - at).max(0.0)
}

/// Moves `editor`'s caret one visual line up or down in `layout` (its text
/// as drawn), to the start or end past the first or last line.
pub fn move_line(editor: &mut Editor, layout: &TextLayout, up: bool, select: bool) {
    let (x, y) = layout.caret(editor.cursor());
    let line = layout.line_height();
    let target = if up { y - line * 0.5 } else { y + line * 1.5 };
    let byte = if target < 0.0 {
        0
    } else if target > layout.height() {
        editor.text().len()
    } else {
        layout.hit(x, target)
    };
    editor.set_cursor(byte, select);
}

/// Applies standard text-editing keys to `editor`. Returns `false` when the
/// key is not an editing key, so the caller may handle it.
///
/// Enter is never handled here; callers decide between submit and newline. Nor is Tab, which goes
/// to the next field or takes what is offered, and never writes a tab: it would be there unseen.
pub fn edit_key(editor: &mut Editor, event: &KeyEvent, mods: ModifiersState, cb: &mut Option<Clipboard>) -> bool {
    edit(editor, (&event.logical_key, event.text.as_deref()), mods, cb)
}

/// [`edit_key`], for a key and the text the keyboard gives for it.
fn edit(
    editor: &mut Editor,
    (key, text): (&Key, Option<&str>),
    mods: ModifiersState,
    cb: &mut Option<Clipboard>,
) -> bool {
    let mac = cfg!(target_os = "macos");
    let primary = if mac { mods.super_key() } else { mods.control_key() };
    let word = if mac { mods.alt_key() } else { mods.control_key() };
    let shift = mods.shift_key();
    match key {
        Key::Named(NamedKey::Enter | NamedKey::Tab) => return false,
        Key::Named(NamedKey::Backspace) => editor.backspace(word),
        Key::Named(NamedKey::Delete) => editor.delete(word),
        Key::Named(NamedKey::ArrowLeft) if mac && primary => editor.home(shift),
        Key::Named(NamedKey::ArrowRight) if mac && primary => editor.end(shift),
        Key::Named(NamedKey::ArrowLeft) => editor.left(word, shift),
        Key::Named(NamedKey::ArrowRight) => editor.right(word, shift),
        Key::Named(NamedKey::Home) => editor.home(shift),
        Key::Named(NamedKey::End) => editor.end(shift),
        Key::Character(c) if primary && c.eq_ignore_ascii_case("z") => {
            if shift {
                editor.redo();
            } else {
                editor.undo();
            }
        }
        // Where Ctrl is the key, Ctrl+Y is the other way to say it.
        Key::Character(c) if primary && !mac && c.eq_ignore_ascii_case("y") => editor.redo(),
        Key::Character(c) if primary && c.eq_ignore_ascii_case("a") => editor.select_all(),
        Key::Character(c) if primary && c.eq_ignore_ascii_case("c") => copy(cb, editor.selected_text()),
        Key::Character(c) if primary && c.eq_ignore_ascii_case("x") => {
            copy(cb, editor.selected_text());
            editor.insert("");
        }
        Key::Character(c) if primary && c.eq_ignore_ascii_case("v") => {
            if let Some(text) = clipboard(cb).and_then(|cb| cb.get_text().ok()) {
                editor.insert(&text);
            }
        }
        _ => match text {
            // Ctrl+Alt is AltGr on Windows/Linux and produces real characters.
            Some(text) if !primary || mods.alt_key() => editor.insert(text),
            _ => return false,
        },
    }
    true
}

/// Whether `key` takes text out of a field: a copy or a cut.
fn takes_text(key: &Key, primary: bool) -> bool {
    primary && matches!(key, Key::Character(c) if c.eq_ignore_ascii_case("c") || c.eq_ignore_ascii_case("x"))
}

/// [`edit_key`] for a field that hides its text (an API key, a secret answer): it is typed and pasted,
/// never copied or cut, which would hand what the stars hide to whatever reads the clipboard.
pub fn edit_secret(editor: &mut Editor, event: &KeyEvent, mods: ModifiersState, cb: &mut Option<Clipboard>) -> bool {
    let primary = if cfg!(target_os = "macos") { mods.super_key() } else { mods.control_key() };
    takes_text(&event.logical_key, primary) || edit_key(editor, event, mods, cb)
}

#[cfg(test)]
mod tests {
    use winit::keyboard::{Key, NamedKey};

    use super::{Editor, ModifiersState, Rect, Spring, TIP_DELAY, Tip, Ui, edit, icon, takes_text};
    use crate::text::{FontId, Fonts, TextLayout};
    use crate::theme;

    #[test]
    fn tab_writes_nothing_into_a_field() {
        let mut editor = Editor::default();
        let (tab, plain) = (Key::Named(NamedKey::Tab), ModifiersState::empty());
        // The keyboard gives a tab for the key: written, it would be there unseen, and the field no longer empty.
        for mods in [plain, ModifiersState::SHIFT] {
            assert!(!edit(&mut editor, (&tab, Some("\t")), mods, &mut None), "the caller's to act on");
        }
        assert_eq!(editor.text(), "");
        // Every other key still writes what it says, and a tab that is pasted stays: it is somebody's code.
        assert!(edit(&mut editor, (&Key::Character("a".into()), Some("a")), plain, &mut None));
        editor.insert("\tb");
        assert_eq!(editor.text(), "a\tb");
    }

    #[test]
    fn a_copy_and_a_cut_take_text_and_nothing_else_does() {
        let typed = |text: &str| Key::Character(text.into());
        assert!(takes_text(&typed("c"), true) && takes_text(&typed("X"), true));
        // Pasting and selecting put nothing on the clipboard; without the modifier the letter is typed.
        assert!(!takes_text(&typed("v"), true) && !takes_text(&typed("a"), true));
        assert!(!takes_text(&typed("c"), false) && !takes_text(&Key::Named(NamedKey::Copy), false));
    }

    /// Where the spring under `id` 1 is, frame by frame of `dt` seconds, sent to 100 from 0.
    fn way(ui: &mut Ui, dt: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|_| {
                ui.begin(dt, 0.0);
                ui.glide(1, 100.0)
            })
            .collect()
    }

    /// An interface in which the spring under `id` 1 is at 0.
    fn at_rest() -> Ui {
        let mut ui = Ui::default();
        ui.begin(0.016, 0.0);
        assert!(ui.glide(1, 0.0).abs() < f32::EPSILON && !ui.animating, "the first time it is there already");
        ui
    }

    #[test]
    fn a_spring_goes_gently_quickly_and_never_past() {
        let mut ui = at_rest();
        let way = way(&mut ui, 1.0 / 60.0, 60);
        assert!(way.windows(2).all(|two| two[1] >= two[0]) && way.iter().all(|at| *at <= 100.0), "{way:?}");
        // It sets off gently: the first frame is not a jump, and the one after it goes further.
        assert!(way[0] < 9.0 && way[1] - way[0] > way[0], "{way:?}");
        assert!(way[15] > 98.0, "as good as there in a quarter of a second: {}", way[15]);
        assert!((way[40] - 100.0).abs() < f32::EPSILON && !ui.animating, "and at rest it asks for no more frames");
    }

    #[test]
    fn a_spring_lands_in_the_same_place_whatever_the_screen_shows() {
        let after = |dt: f32, frames: usize| way(&mut at_rest(), dt, frames)[frames - 1];
        let (slow, fast) = (after(0.05, 2), after(0.1 / 24.0, 24));
        assert!((slow - fast).abs() < 0.5, "{slow} at 20 frames a second, {fast} at 240");
    }

    #[test]
    fn a_spring_turns_without_a_jolt_and_holds_still_when_asked() {
        let mut ui = at_rest();
        let up = way(&mut ui, 1.0 / 120.0, 8);
        ui.begin(1.0 / 120.0, 0.0);
        let turned = ui.glide(1, 0.0);
        assert!(turned > up[7], "it still goes on a moment: {turned} after {}", up[7]);
        // What the user holds is where they hold it, and goes on from there.
        ui.hold(1, 40.0);
        ui.begin(1.0 / 120.0, 0.0);
        let let_go = ui.glide(1, 0.0);
        assert!((35.0..40.0).contains(&let_go), "{let_go}");
        // Less motion: there at once, and nothing asks for another frame.
        ui.still = true;
        ui.begin(1.0 / 120.0, 0.0);
        assert!((ui.glide(1, 100.0) - 100.0).abs() < f32::EPSILON && (ui.arrive(2) - 1.0).abs() < f32::EPSILON);
        assert!(!ui.animating);
        // A step of no time moves nothing.
        let mut spring = Spring { at: 3.0, speed: 0.0 };
        spring.step(10.0, 0.0, 0.2);
        assert!((spring.at - 3.0).abs() < 1e-5);
    }

    #[test]
    fn a_tooltip_shows_once_the_mouse_has_rested() {
        let mut ui = Ui { mouse: (5.0, 5.0), ..Ui::default() };
        let row = Rect::new(0.0, 0.0, 10.0, 10.0);
        let at = |ui: &mut Ui, time: f32| {
            ui.begin(0.1, time);
            ui.tip(1, row, || Tip::text("whole"));
            ui.tip.as_ref().map(|(_, _, tip)| tip.text.clone())
        };
        assert_eq!(at(&mut ui, 1.0), None, "not at once");
        assert!(ui.next_tip().is_some_and(|left| (left - TIP_DELAY).abs() < 1e-4), "the app wakes for it");
        assert_eq!(at(&mut ui, 1.2), None);
        assert_eq!(at(&mut ui, 1.5).as_deref(), Some("whole"));
        assert_eq!(ui.next_tip(), None);
        // The mouse leaves and comes back: it waits again.
        ui.mouse = (50.0, 50.0);
        assert_eq!(at(&mut ui, 1.6), None);
        ui.mouse = (5.0, 5.0);
        ui.begin(0.1, 1.7);
        assert_eq!(at(&mut ui, 1.8), None);
        // A press puts it away.
        ui.down = true;
        assert_eq!(at(&mut ui, 3.0), None);
    }

    #[test]
    fn icons_are_square_glyphs_of_the_icon_font() {
        let fonts = Fonts::load();
        let all = [
            icon::ARROW_UP,
            icon::ARROW_OUT,
            icon::ENLARGE,
            icon::ZOOM_IN,
            icon::ZOOM_OUT,
            icon::FIT,
            icon::BRAIN,
            icon::CHECK,
            icon::CHEVRON_DOWN,
            icon::CHEVRON_LEFT,
            icon::CHEVRON_UP,
            icon::CHEVRON_RIGHT,
            icon::PEN,
            icon::TRASH,
            icon::COPY,
            icon::GLOBE,
            icon::PLUS,
            icon::SEARCH,
            icon::SETTINGS,
            icon::X,
            icon::IMAGE,
            icon::EYE,
            icon::EYE_OFF,
            icon::SERVER,
            icon::KEY,
            icon::REFRESH,
            icon::LINK,
            icon::HISTORY,
            icon::PHONE,
            icon::PHONE_OFF,
            icon::MIC,
            icon::MIC_OFF,
            icon::TERMINAL,
            icon::FILE,
            icon::FOLDER,
            icon::BOT,
            icon::USER,
            icon::SPARKLES,
            icon::SHIELD,
            icon::ZAP,
            icon::PLUG,
            icon::AUDIO,
            icon::LIST,
            icon::WRENCH,
            icon::ALERT,
            icon::SLASH,
            icon::PAPERCLIP,
            icon::PANEL,
            icon::CHART,
            icon::BRANCH,
            icon::COMMIT,
            icon::FORK,
            icon::BELL,
            icon::QUESTION,
            icon::GAUGE,
            icon::VOLUME,
            icon::NEW_LINE,
            icon::VOLUME_LOW,
            icon::HOURGLASS,
            icon::APP_WINDOW,
            icon::COFFEE,
            icon::MONITOR,
            icon::PULL,
            icon::PULL_DRAFT,
            icon::PULL_CLOSED,
            icon::MERGE,
            icon::ROUTE,
            icon::HEXAGON,
            icon::MESSAGE,
            icon::KEYBOARD,
            icon::LANGUAGES,
            icon::TYPE,
            icon::SPACE,
            icon::ERASER,
            icon::TIMER,
            icon::CPU,
            icon::PAUSE,
            icon::LOCK,
            icon::BOOK,
            icon::LEAD,
            icon::SEND,
        ];
        for glyph in all {
            assert_eq!(fonts.resolve(FontId::ICON, glyph, None).0, FontId::ICON, "{:x}", u32::from(glyph));
            // `icon::draw` centres on the advance: it must be the em.
            let layout = TextLayout::new(&fonts, &glyph.to_string(), theme::icon(16.0), None, 1.0);
            assert!((layout.width() - 16.0).abs() < 0.5, "{:x}: {}", u32::from(glyph), layout.width());
        }
    }
}
