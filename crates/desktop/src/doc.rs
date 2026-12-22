//! Laid-out message documents.
//!
//! A [`Doc`] turns Markdown blocks into positioned text pieces (each a
//! [`TextLayout`] plus its plain text, for selection and copying) and
//! decorations (code frames, quote bars, rules, tables, list markers).
//! Rebuilding after a streamed delta reuses every block that did not change,
//! so long replies stay cheap to update.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

use crate::diagram::{Measurer, Picture as Drawing};
use crate::highlight::{self, Token};
use crate::image::{Lookup, MAX_THUMB};
use crate::markdown::{self, Align as ColumnAlign, Block, Inline, Mark, Picture};
use crate::paint::{Color, Painter, Rect, fade};
use crate::text::{BACKGROUND, FontId, Fonts, Run, STRIKE, Style, TextLayout, UNDERLINE};
use crate::theme::{self, Palette};

/// Ink slots used by document runs; see [`inks`].
pub const INK_TEXT: u8 = 0;
const INK_LINK: u8 = 1;
const INK_CODE: u8 = 2;
const INK_SYNTAX: u8 = 3;
/// Secondary text (quotes, reasoning).
pub const INK_MUTED: u8 = 9;

/// The colours behind each ink slot for palette `t`, with `text` as slot 0.
#[must_use]
pub fn inks(t: &Palette, text: Color) -> [Color; 10] {
    let s = t.syntax;
    [text, t.link, text, s[0], s[1], s[2], s[3], s[4], s[5], t.text_muted]
}

/// How a line of a diff stands to the file it is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffKind {
    /// In the file before and after.
    Context,
    /// New in the file.
    Added,
    /// Gone from the file.
    Removed,
    /// Not of the file: where a part of it begins, or how much is not shown.
    Note,
}

/// The colours of a diff's lines (see [`Doc::diff`]): the lines both have in `text`.
fn diff_inks(t: &Palette, text: Color) -> [Color; 4] {
    [text, t.positive, t.danger, t.text_faint]
}

/// How far the wash behind a changed line reaches past the text at each side.
const WASH_BLEED: f32 = 10.0;

/// Vertical space between blocks.
const BLOCK_GAP: f32 = 12.0;
/// Vertical space between list items.
const ITEM_GAP: f32 = 4.0;
/// Indentation of list item contents.
const LIST_INDENT: f32 = 24.0;
/// Height of a code block's header strip.
const CODE_HEADER: f32 = 32.0;
/// Inner padding of code blocks.
const CODE_PAD: f32 = 12.0;
/// Code font size.
const CODE_STYLE: Style = Style::mono(13.0);
/// The tallest a reply's picture is shown in the conversation.
const PICTURE_HEIGHT: f32 = 300.0;
/// The smallest a diagram is drawn to fit the width there is: one that is wider still scrolls.
const DIAGRAM_SMALLEST: f32 = 0.7;
/// Most lines a diagram's card says it left out.
const PROBLEMS_SAID: usize = 8;
/// The least height a row of pictures shrinks them to before the next goes
/// to a row of its own (a picture smaller than that is shown whole).
const PICTURE_ROW: f32 = 160.0;
/// Space between pictures.
const PICTURE_GAP: f32 = 8.0;
/// The steps a picture made smaller than it is grows and shrinks by, so a
/// window being resized decodes it again only now and then.
const PICTURE_STEP: f32 = 8.0;
/// How much of a picture file is read for the size its header gives.
const PICTURE_HEAD: u64 = 256 << 10;
/// Most names in one block's running text that are looked for on disk
/// ([`written_out`]): what a block costs to lay out stays small whatever
/// it says.
const NAMES_LOOKED_FOR: usize = 32;
/// Most words a path written out from its root may run on over after its
/// first: a folder's name may have blanks in it (`C:\Program Files\App`).
const WORDS_ON: usize = 6;

/// A selectable run of text at a position inside the document.
pub struct TextPiece {
    /// Left edge relative to the document.
    pub x: f32,
    /// Top edge relative to the document.
    pub y: f32,
    /// The laid-out text.
    pub layout: TextLayout,
    /// Its plain text (what gets copied).
    pub text: String,
    /// Separator before this piece when copying across pieces.
    pub sep: &'static str,
    /// Link targets of this piece's link runs.
    links: Vec<String>,
    /// For code: the code block's number and its frame width.
    code: Option<(usize, f32)>,
}

impl TextPiece {
    /// The visible part, with code scrolled by `scroll`.
    fn rect(&self, scroll: f32) -> Rect {
        let w = self.layout.width().max(4.0);
        match self.code {
            Some((_, window)) => {
                Rect::new(self.x, self.y, (w - scroll).min(window - 2.0 * CODE_PAD), self.layout.height())
            }
            None => Rect::new(self.x, self.y, w, self.layout.height()),
        }
    }
}

/// Non-text elements of a document.
pub enum Deco {
    /// Horizontal rule.
    Rule {
        /// Width.
        w: f32,
    },
    /// Bar left of a block quote.
    QuoteBar {
        /// Height.
        h: f32,
    },
    /// Frame, header and copy button of a code block.
    Code {
        /// Frame width.
        w: f32,
        /// Frame height.
        h: f32,
        /// Width of the code plus padding; more than `w` when it scrolls.
        content_w: f32,
        /// Language label.
        lang: String,
        /// The code, for the copy button.
        code: String,
        /// Number of this code block within the document.
        index: usize,
    },
    /// A diagram, drawn from the text of a code block that describes one: its frame, its header
    /// and the picture.
    Diagram {
        /// Frame width.
        w: f32,
        /// Frame height.
        h: f32,
        /// Width of the picture plus padding; more than `w` when it scrolls.
        content_w: f32,
        /// What kind of diagram it is.
        name: &'static str,
        /// The lines of its text that were not understood and left out: each line's number and why.
        problems: Vec<(usize, String)>,
        /// The text it was drawn from, for the copy button and for opening it large.
        source: String,
        /// Number of this block among the document's code blocks.
        index: usize,
        /// The diagram itself.
        picture: Drawing,
    },
    /// Table grid.
    Table {
        /// Column boundaries relative to the table's left edge.
        cols: Vec<f32>,
        /// Row boundaries relative to the table's top.
        rows: Vec<f32>,
    },
    /// List bullet or number.
    Marker(TextLayout),
    /// Task list checkbox.
    Checkbox {
        /// Ticked.
        checked: bool,
    },
    /// A picture on disk, at its own proportions and never larger than it is.
    Picture {
        /// The file.
        path: String,
        /// Width.
        w: f32,
        /// Height.
        h: f32,
    },
    /// The wash behind the added or removed lines of a diff.
    Wash {
        /// Width.
        w: f32,
        /// Height.
        h: f32,
        /// Whether the lines were added (removed otherwise).
        added: bool,
    },
}

/// A decoration at a position inside the document.
pub struct DecoPiece {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// What to draw.
    pub deco: Deco,
}

/// A position inside a document: text piece and byte offset.
pub type DocPos = (usize, usize);

/// What the user did with a document this frame.
#[derive(Default)]
pub struct DocEvent {
    /// Index of the code block whose copy button was clicked.
    pub copy_code: Option<usize>,
    /// A link that was clicked.
    pub open_link: Option<String>,
    /// The file of a picture that was clicked, to be opened whole.
    pub open_picture: Option<String>,
    /// The text of a diagram that was clicked, to be opened large.
    pub open_diagram: Option<String>,
}

/// A laid-out document.
#[derive(Default)]
pub struct Doc {
    /// Selectable text, in reading order.
    pub texts: Vec<TextPiece>,
    /// Decorations, drawn beneath the text.
    pub decos: Vec<DecoPiece>,
    /// Total height in logical pixels.
    pub height: f32,
    /// Blocks this document was built from, for incremental rebuilds.
    blocks: Vec<Block>,
    /// After each top-level block: text count, deco count, code count and `y`.
    block_ends: Vec<(usize, usize, usize, f32)>,
    /// Width and scale the layout is valid for.
    key: (u32, u32),
    /// Sideways scroll of each code block, which never wraps.
    code_scroll: Vec<f32>,
    /// Code block whose scrollbar is being dragged, and its scroll at the press.
    code_drag: Option<(usize, f32)>,
    /// The lines of a diff ([`Doc::diff`]): its runs are drawn in the diff's colours.
    diff: bool,
    /// What the next draw washes under the text, over frames and other
    /// decorations (so it shows in a code block too): what is marked and
    /// what a search found.
    washes: Vec<Wash>,
}

/// A stretch of a text piece washed in a colour, under its text.
struct Wash {
    /// The piece, and the bytes of its text.
    piece: usize,
    range: Range<usize>,
    /// It runs on into the next piece: the last line gets a small tail.
    continues: bool,
    color: Color,
}

/// Layout state while building.
struct Builder<'a> {
    fonts: &'a Fonts,
    scale: f32,
    texts: Vec<TextPiece>,
    decos: Vec<DecoPiece>,
    codes: usize,
    /// The folder a picture's relative path is from; an empty one finds
    /// only pictures named from the root.
    folder: &'a Path,
}

impl Doc {
    /// A document of plain text in `style` (user messages, errors).
    #[must_use]
    pub fn plain(fonts: &Fonts, text: &str, style: Style, width: f32, scale: f32) -> Self {
        let layout = TextLayout::new(fonts, text, style, Some(width), scale);
        let height = layout.height();
        Self {
            texts: vec![TextPiece {
                x: 0.0,
                y: 0.0,
                layout,
                text: text.to_owned(),
                sep: "",
                links: Vec::new(),
                code: None,
            }],
            height,
            key: (width.to_bits(), scale.to_bits()),
            ..Self::default()
        }
    }

    /// A document of the `lines` of a diff in `style`, each after its sign
    /// (`+`, `-`, or a blank) and wrapped at `width`: added and removed
    /// lines in the diff's colours on a faint wash of them, the lines both
    /// have in the colour it is drawn with, notes fainter.
    #[must_use]
    pub fn diff(fonts: &Fonts, lines: &[(DiffKind, String)], style: Style, width: f32, scale: f32) -> Self {
        let mut text = String::new();
        let mut spans = Vec::new();
        // Where each line ends in `text`, to tell which line a wrapped row belongs to.
        let mut ends = Vec::with_capacity(lines.len());
        for (kind, line) in lines {
            if !text.is_empty() {
                text.push('\n');
            }
            let start = text.len();
            let (sign, ink) = match kind {
                DiffKind::Context => (" ", 0),
                DiffKind::Added => ("+", 1),
                DiffKind::Removed => ("-", 2),
                DiffKind::Note => ("", 3),
            };
            text.push_str(sign);
            // A tab has no width of its own here; a carriage return is no part of the line.
            for c in line.chars() {
                match c {
                    '\t' => text.push_str("    "),
                    '\r' => {}
                    c => text.push(c),
                }
            }
            if ink != 0 && text.len() > start {
                spans.push((start..text.len(), Run { ink, ..Run::plain(style.font) }));
            }
            ends.push((text.len(), *kind));
        }
        let layout = TextLayout::rich(fonts, &text, &spans, style, Some(width), scale);
        let row = layout.line_height();
        let mut decos: Vec<DecoPiece> = Vec::new();
        for (start, _, y) in layout.line_spans() {
            let kind = ends.get(ends.partition_point(|(end, _)| *end < start)).map(|(_, kind)| *kind);
            let added = match kind {
                Some(DiffKind::Added) => true,
                Some(DiffKind::Removed) => false,
                _ => continue,
            };
            // Rows of one kind that follow each other share a wash.
            match decos.last_mut() {
                Some(DecoPiece { y: top, deco: Deco::Wash { h, added: same, .. }, .. })
                    if *same == added && (*top + *h - y).abs() < 0.5 =>
                {
                    *h += row;
                }
                _ => decos.push(DecoPiece {
                    x: -WASH_BLEED,
                    y,
                    deco: Deco::Wash { w: width + 2.0 * WASH_BLEED, h: row, added },
                }),
            }
        }
        let height = layout.height();
        Self {
            texts: vec![TextPiece { x: 0.0, y: 0.0, layout, text, sep: "", links: Vec::new(), code: None }],
            decos,
            height,
            key: (width.to_bits(), scale.to_bits()),
            diff: true,
            ..Self::default()
        }
    }

    /// Lays out Markdown `src` at `width`. `previous`, when laid out at the
    /// same width and scale, donates every leading block that is unchanged.
    /// `base_ink` colours plain text (e.g. [`INK_MUTED`] for reasoning). It
    /// is what an agent working in `folder` wrote: the pictures it shows are
    /// found from there.
    #[must_use]
    pub fn markdown_in(
        fonts: &Fonts,
        src: &str,
        (width, scale): (f32, f32),
        base_ink: u8,
        folder: &Path,
        mut previous: Option<Self>,
    ) -> Self {
        let blocks = markdown::parse(src);
        let key = (width.to_bits(), scale.to_bits());
        let mut b = Builder { fonts, scale, texts: Vec::new(), decos: Vec::new(), codes: 0, folder };
        let mut block_ends = Vec::with_capacity(blocks.len());
        let mut y = 0.0;
        let mut reused = 0;
        // Code blocks keep their scroll while a reply streams in.
        let (mut code_scroll, code_drag) =
            previous.as_mut().map(|p| (std::mem::take(&mut p.code_scroll), p.code_drag)).unwrap_or_default();
        if let Some(prev) = previous.filter(|p| p.key == key) {
            reused = prev.blocks.iter().zip(&blocks).take_while(|(a, b)| a == b).count();
            // The last reused block's end marks where rebuilding resumes.
            if let Some(&(texts, decos, codes, end_y)) = reused.checked_sub(1).and_then(|i| prev.block_ends.get(i)) {
                b.texts = prev.texts;
                b.texts.truncate(texts);
                b.decos = prev.decos;
                b.decos.truncate(decos);
                b.codes = codes;
                y = end_y;
                block_ends.extend_from_slice(&prev.block_ends[..reused]);
            } else {
                reused = 0;
            }
        }
        for block in &blocks[reused..] {
            let first = b.texts.is_empty() && b.decos.is_empty();
            let gap = if first { 0.0 } else { BLOCK_GAP };
            let sep = if first { "" } else { "\n\n" };
            let h = b.block(block, 0.0, y + gap, width, base_ink, sep);
            // A block that shows nothing (pictures that are not there) takes no room.
            if h > 0.0 {
                y += gap + h;
            }
            block_ends.push((b.texts.len(), b.decos.len(), b.codes, y));
        }
        code_scroll.resize(b.codes, 0.0);
        for piece in &b.decos {
            // What fits its frame now is not scrolled any more: nothing would scroll it back.
            if let Deco::Code { w, content_w, index, .. } | Deco::Diagram { w, content_w, index, .. } = &piece.deco
                && content_w <= w
            {
                code_scroll[*index] = 0.0;
            }
        }
        Self {
            texts: b.texts,
            decos: b.decos,
            height: y,
            blocks,
            block_ends,
            key,
            code_scroll,
            code_drag,
            diff: false,
            washes: Vec::new(),
        }
    }

    /// Lays out one run of words `src` in `style` at `width`, with its
    /// inline Markdown (emphasis, code, links) and nothing of blocks: every
    /// line break stays where it was written. It is what an agent working
    /// in `folder` wrote where no reply is (a question it asks): the files
    /// it names are found from there, as a reply's are.
    #[must_use]
    pub fn inline_in(fonts: &Fonts, src: &str, style: Style, (width, scale): (f32, f32), folder: &Path) -> Self {
        let mut b = Builder { fonts, scale, texts: Vec::new(), decos: Vec::new(), codes: 0, folder };
        let inline = markdown::parse_inline(src);
        let inline = with_files(&inline, folder).unwrap_or(inline);
        let layout = b.inline(&inline, style, width, INK_TEXT);
        let height = b.text(0.0, 0.0, layout, &inline, "");
        Self { texts: b.texts, height, key: (width.to_bits(), scale.to_bits()), ..Self::default() }
    }

    /// How far a piece is scrolled sideways (code only).
    fn scroll_of(&self, piece: &TextPiece) -> f32 {
        piece.code.and_then(|(index, _)| self.code_scroll.get(index)).copied().unwrap_or(0.0)
    }

    /// Whether the layout was made for this width and scale.
    #[must_use]
    pub fn fits(&self, width: f32, scale: f32) -> bool {
        self.key == (width.to_bits(), scale.to_bits())
    }

    /// The text position nearest to `(x, y)` (document coordinates).
    #[must_use]
    pub fn hit(&self, x: f32, y: f32) -> Option<DocPos> {
        let distance = |r: Rect| {
            let dx = (r.x - x).max(x - r.right()).max(0.0);
            let dy = (r.y - y).max(y - r.bottom()).max(0.0);
            // Rows matter more than columns: prefer the piece on this line.
            dy * 4.0 + dx
        };
        let rect = |piece: &TextPiece| piece.rect(self.scroll_of(piece));
        let (index, piece) =
            self.texts.iter().enumerate().min_by(|a, b| distance(rect(a.1)).total_cmp(&distance(rect(b.1))))?;
        // Code scrolled out of sight at either side is not what the mouse is beside: what shows at that edge is.
        let x = match piece.code {
            Some((_, window)) => x.clamp(piece.x, piece.x + (window - 2.0 * CODE_PAD).max(0.0)),
            None => x,
        };
        let byte = piece
            .layout
            .hit(x - piece.x + self.scroll_of(piece), (y - piece.y).clamp(0.0, piece.layout.height() - 0.01));
        Some((index, byte))
    }

    /// While a drag marks text into the piece at `pos`, the mouse at `x` (document coordinates): when that is
    /// a code block that scrolls and the mouse is past the side of what shows, the block scrolls on, faster
    /// the further past, `dt` seconds' worth. Returns whether it moved.
    pub fn drag_code(&mut self, pos: DocPos, x: f32, dt: f32) -> bool {
        let Some(piece) = self.texts.get(pos.0) else { return false };
        let Some((index, window)) = piece.code else { return false };
        let shown = (window - 2.0 * CODE_PAD).max(0.0);
        let most = (piece.layout.width() - shown).max(0.0);
        let beyond = crate::ui::past(x, piece.x, piece.x + shown);
        let Some(scroll) = self.code_scroll.get_mut(index) else { return false };
        let to = (*scroll + beyond * dt * crate::ui::DRAG_SCROLL).clamp(0.0, most);
        let moved = (to - *scroll).abs() > f32::EPSILON;
        *scroll = to;
        moved
    }

    /// The word (or single other character) around a position.
    #[must_use]
    pub fn word(&self, (piece, byte): DocPos) -> Range<usize> {
        let Some(text) = self.texts.get(piece).map(|p| p.text.as_str()) else {
            return 0..0;
        };
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let at = text[byte.min(text.len())..].chars().next();
        if !at.is_some_and(is_word) {
            return byte..byte + at.map_or(0, char::len_utf8);
        }
        let start = text[..byte]
            .rfind(|c: char| !is_word(c))
            .map_or(0, |i| i + text[i..].chars().next().map_or(1, char::len_utf8));
        let end = text[byte..].find(|c: char| !is_word(c)).map_or(text.len(), |i| byte + i);
        start..end
    }

    /// Plain text between two positions, pieces joined by their separators.
    #[must_use]
    pub fn text_between(&self, from: DocPos, to: DocPos) -> String {
        let mut out = String::new();
        for (index, piece) in self.texts.iter().enumerate().take(to.0 + 1).skip(from.0) {
            let start = if index == from.0 { from.1 } else { 0 };
            let end = if index == to.0 { to.1 } else { piece.text.len() };
            if index != from.0 {
                out.push_str(piece.sep);
            }
            out.push_str(piece.text.get(start..end).unwrap_or_default());
        }
        out
    }

    /// End position of the document.
    #[must_use]
    pub fn end(&self) -> DocPos {
        self.texts.last().map_or((0, 0), |p| (self.texts.len() - 1, p.text.len()))
    }

    /// Has the next draw show the selection between two ordered positions, in `color`.
    pub fn mark_selection(&mut self, from: DocPos, to: DocPos, color: Color) {
        for (index, piece) in self.texts.iter().enumerate().take(to.0 + 1).skip(from.0) {
            let first = if index == from.0 { from.1 } else { 0 };
            let last = if index == to.0 { to.1 } else { piece.text.len() };
            self.washes.push(Wash { piece: index, range: first..last, continues: index < to.0, color });
        }
    }

    /// Has the next draw wash the bytes `range` of the text piece `piece`
    /// in `color`: a place a search found. Returns the top and bottom of
    /// where that is, for a document drawn at `origin`, or `None` when the
    /// document has no such text.
    pub fn mark(&mut self, origin: (f32, f32), piece: usize, range: Range<usize>, color: Color) -> Option<(f32, f32)> {
        let text = self.texts.get(piece)?;
        text.text.get(range.clone())?;
        let line_h = text.layout.line_height();
        let top = origin.1 + text.y;
        let lines = text.layout.selection_spans(range.start, range.end, false).map(|(_, _, y)| top + y);
        let ends =
            lines.fold(None, |ends: Option<(f32, f32)>, y| Some((ends.map_or(y, |(first, _)| first), y + line_h)));
        self.washes.push(Wash { piece, range, continues: false, color });
        ends
    }

    /// Draws what was to be washed under the text, once.
    fn draw_washes(&mut self, p: &mut Painter, origin: (f32, f32)) {
        let view = p.clip();
        for wash in std::mem::take(&mut self.washes) {
            let Some(piece) = self.texts.get(wash.piece) else { continue };
            let line_h = piece.layout.line_height();
            let left = origin.0 + piece.x - self.scroll_of(piece);
            // Scrolled code stays inside its frame.
            let clip = piece.code.map(|(_, window)| p.push_clip(code_window(origin, piece, window)));
            for (x0, x1, y) in piece.layout.selection_spans(wash.range.start, wash.range.end, wash.continues) {
                let top = origin.1 + piece.y + y;
                if top < view.bottom() && top + line_h > view.y {
                    p.rect(Rect::new(left + x0, top, x1 - x0, line_h), wash.color, 2.0);
                }
            }
            if let Some(clip) = clip {
                p.set_clip(clip);
            }
        }
    }

    /// Draws the document at `origin`. `interactive` enables hover and clicks;
    /// `copied` is the code block currently showing "Copied".
    pub fn draw(
        &mut self,
        p: &mut Painter,
        ui: &mut crate::ui::Ui,
        origin: (f32, f32),
        text: Color,
        interactive: bool,
        copied: Option<usize>,
    ) -> DocEvent {
        let t = p.theme;
        let clip = p.clip();
        let (top, bottom) = (clip.y - origin.1, clip.bottom() - origin.1);
        let mut event = DocEvent::default();
        for piece in &self.decos {
            let (x, y) = (origin.0 + piece.x, origin.1 + piece.y);
            match &piece.deco {
                Deco::Rule { w } => p.rect(Rect::new(x, y, *w, 1.0), t.border, 0.0),
                Deco::QuoteBar { h } => p.rect(Rect::new(x, y, 3.0, *h), t.border_strong, 1.5),
                Deco::Code { w, h, content_w, lang, index, .. } => {
                    if piece.y > bottom || piece.y + h < top {
                        continue;
                    }
                    let frame = Rect::new(x, y, *w, *h);
                    p.bordered(frame, t.code_bg, theme::RADIUS, 1.0, t.border);
                    p.rect(Rect::new(x, y + CODE_HEADER - 1.0, *w, 1.0), t.border, 0.0);
                    let label = if lang.is_empty() { "code" } else { lang.as_str() };
                    let label = p.layout(label, theme::CAPTION, None);
                    p.text(&label, x + CODE_PAD, y + (CODE_HEADER - label.height()) * 0.5, t.text_faint);
                    let copy = if copied == Some(*index) { "✓ Copied" } else { "Copy" };
                    let button = Rect::new(x + w - 78.0, y + 4.0, 72.0, CODE_HEADER - 8.0);
                    // Only refuse clicks through the header onto a button scrolled beneath it.
                    let enabled = interactive || !ui.hovered(button);
                    let clicked = crate::ui::button(p, ui, button, copy, crate::ui::ButtonStyle::Ghost, enabled);
                    if clicked {
                        event.copy_code = Some(*index);
                    }
                    if content_w > w {
                        let body = Rect::new(x, y + CODE_HEADER, *w, h - CODE_HEADER);
                        let scroll = &mut self.code_scroll[*index];
                        let dragging = &mut self.code_drag;
                        scroll_code(p, ui, body, *content_w, (scroll, dragging, *index), interactive);
                    }
                }
                Deco::Diagram { w, h, content_w, name, problems, source, index, picture } => {
                    if piece.y > bottom || piece.y + h < top {
                        continue;
                    }
                    let frame = Rect::new(x, y, *w, *h);
                    p.bordered(frame, t.code_bg, theme::RADIUS, 1.0, t.border);
                    p.rect(Rect::new(x, y + CODE_HEADER - 1.0, *w, 1.0), t.border, 0.0);
                    let label = p.layout(name, theme::CAPTION, None);
                    let line = y + (CODE_HEADER - label.height()) * 0.5;
                    p.text(&label, x + CODE_PAD, line, t.text_faint);
                    if !problems.is_empty() {
                        let said = if problems.len() == 1 {
                            "1 line left out".to_owned()
                        } else {
                            format!("{} lines left out", problems.len())
                        };
                        let said = p.layout(&said, theme::CAPTION, None);
                        let at =
                            Rect::new(x + CODE_PAD + label.width() + 10.0, y + 4.0, said.width(), CODE_HEADER - 8.0);
                        p.text(&said, at.x, line, t.danger);
                        ui.tip(crate::ui::id(("diagram-left-out", index, at.y.to_bits())), at, || left_out(problems));
                    }
                    let copy = if copied == Some(*index) { "✓ Copied" } else { "Copy" };
                    let button = Rect::new(x + w - 78.0, y + 4.0, 72.0, CODE_HEADER - 8.0);
                    let larger = Rect::new(button.x - 28.0, y + 4.0, 24.0, CODE_HEADER - 8.0);
                    // Only refuse clicks through the header onto a button scrolled beneath it.
                    let enabled = interactive || !(ui.hovered(button) || ui.hovered(larger));
                    if crate::ui::button(p, ui, button, copy, crate::ui::ButtonStyle::Ghost, enabled) {
                        event.copy_code = Some(*index);
                    }
                    if crate::ui::icon_button(p, ui, larger, crate::ui::icon::ENLARGE, enabled) {
                        event.open_diagram = Some(source.clone());
                    }
                    let body = Rect::new(x + 1.0, y + CODE_HEADER, *w - 2.0, h - CODE_HEADER - 1.0);
                    let scrolls = content_w > w;
                    let scroll = self.code_scroll.get(*index).copied().unwrap_or(0.0);
                    // In the middle of its frame, or from its left edge when it is wider than that.
                    let left = if scrolls { x + CODE_PAD - scroll } else { x + (w - picture.size.0) * 0.5 };
                    let inner = p.push_clip(body);
                    picture.draw(p, (left.round(), y + CODE_HEADER + CODE_PAD), t.code_bg);
                    p.set_clip(inner);
                    if scrolls && let Some(scroll) = self.code_scroll.get_mut(*index) {
                        scroll_code(p, ui, body, *content_w, (scroll, &mut self.code_drag, *index), interactive);
                    }
                    let shown = Rect::new(
                        left.max(body.x),
                        body.y,
                        picture.size.0.min(body.w),
                        body.h - if scrolls { 12.0 } else { 0.0 },
                    );
                    if interactive && self.code_drag.is_none() && ui.hovered(shown) && clip.contains(ui.mouse) {
                        ui.cursor = winit::window::CursorIcon::Pointer;
                        // A click, not the end of a drag.
                        let still = (ui.press_pos.0 - ui.mouse.0).hypot(ui.press_pos.1 - ui.mouse.1) < 4.0;
                        if ui.released && still && shown.contains(ui.press_pos) {
                            event.open_diagram = Some(source.clone());
                        }
                    }
                }
                Deco::Table { cols, rows } => {
                    let (table_w, table_h) = (cols.last().copied().unwrap_or(0.0), rows.last().copied().unwrap_or(0.0));
                    let header = rows.get(1).copied().unwrap_or(table_h);
                    p.bordered(Rect::new(x, y, table_w, table_h), [0.0; 4], theme::RADIUS, 1.0, t.border_strong);
                    p.rect(
                        Rect::new(x + 1.0, y + 1.0, table_w - 2.0, header - 1.0),
                        fade(t.text, 0.04),
                        theme::RADIUS - 1.0,
                    );
                    for &row in &rows[1..rows.len().saturating_sub(1)] {
                        p.rect(Rect::new(x, y + row, table_w, 1.0), t.border, 0.0);
                    }
                    for &col in &cols[1..cols.len().saturating_sub(1)] {
                        p.rect(Rect::new(x + col, y, 1.0, table_h), t.border, 0.0);
                    }
                }
                Deco::Picture { path, w, h } => {
                    if piece.y > bottom || piece.y + h < top {
                        continue;
                    }
                    let frame = Rect::new(x, y, *w, *h);
                    // While it is read the room it takes stays empty; laid out at its size, nothing moves when it comes.
                    if p.image(path, frame, theme::RADIUS) == Lookup::Failed {
                        p.bordered(frame, t.surface, theme::RADIUS, 1.0, t.border);
                        let middle = (frame.x + frame.w * 0.5, frame.y + frame.h * 0.5);
                        crate::ui::icon::draw(p, crate::ui::icon::IMAGE, middle, 18.0, t.text_faint);
                    } else if interactive && ui.hovered(frame) && clip.contains(ui.mouse) {
                        ui.cursor = winit::window::CursorIcon::Pointer;
                        // A click, not the end of a drag-selection.
                        let still = (ui.press_pos.0 - ui.mouse.0).hypot(ui.press_pos.1 - ui.mouse.1) < 4.0;
                        if ui.released && still && frame.contains(ui.press_pos) {
                            event.open_picture = Some(path.clone());
                        }
                    }
                }
                Deco::Wash { w, h, added } => {
                    if piece.y > bottom || piece.y + h < top {
                        continue;
                    }
                    p.rect(Rect::new(x, y, *w, *h), fade(if *added { t.positive } else { t.danger }, 0.1), 0.0);
                }
                Deco::Marker(layout) => p.text(layout, x, y, t.text_faint),
                Deco::Checkbox { checked } => {
                    let check = Rect::new(x, y + 4.0, 14.0, 14.0);
                    if *checked {
                        p.rect(check, t.accent, 3.0);
                        p.label_centered("✓", Style::semibold(11.0), check, t.on_accent);
                    } else {
                        p.bordered(check, [0.0; 4], 3.0, 1.5, t.border_strong);
                    }
                }
            }
        }

        self.draw_washes(p, origin);
        let (prose, diff) = (inks(&t, text), diff_inks(&t, text));
        let inks: &[Color] = if self.diff { &diff } else { &prose };
        let code_bg = fade(t.text, 0.08);
        for piece in &self.texts {
            if piece.y > bottom || piece.y + piece.layout.height() < top {
                continue;
            }
            let (x, y) = (origin.0 + piece.x - self.scroll_of(piece), origin.1 + piece.y);
            let clip = piece.code.map(|(_, window)| p.push_clip(code_window(origin, piece, window)));
            p.rich(&piece.layout, x, y, inks, code_bg);
            if let Some(clip) = clip {
                p.set_clip(clip);
            }
            if interactive
                && !piece.links.is_empty()
                && ui.hovered(Rect::new(x, y, piece.layout.width(), piece.layout.height()))
            {
                let under = |(mx, my): (f32, f32)| piece.layout.link_at(mx - x, my - y);
                if let Some(index) = under(ui.mouse) {
                    ui.cursor = winit::window::CursorIcon::Pointer;
                    // A click, not the end of a drag-selection, on the same link.
                    let still = (ui.press_pos.0 - ui.mouse.0).hypot(ui.press_pos.1 - ui.mouse.1) < 4.0;
                    if ui.released && still && under(ui.press_pos) == Some(index) {
                        event.open_link = piece.links.get(usize::from(index)).cloned();
                    }
                }
            }
        }
        event
    }

    /// Code of the block with this index, for copying: of a diagram, the text it was drawn from.
    #[must_use]
    pub fn code(&self, index: usize) -> Option<&str> {
        self.decos.iter().find_map(|d| match &d.deco {
            Deco::Code { code, index: i, .. } | Deco::Diagram { source: code, index: i, .. } if *i == index => {
                Some(code.as_str())
            }
            _ => None,
        })
    }
}

/// What a diagram's card says of the lines it left out.
fn left_out(problems: &[(usize, String)]) -> crate::tip::Tip {
    let mut tip = crate::tip::Tip { title: "Not understood".to_owned(), ..crate::tip::Tip::default() };
    for (line, why) in problems.iter().take(PROBLEMS_SAID) {
        tip.rows.push(crate::tip::Row {
            name: format!("Line {line}"),
            detail: why.clone(),
            ..crate::tip::Row::default()
        });
    }
    if problems.len() > PROBLEMS_SAID {
        tip.note = format!("and {} more", problems.len() - PROBLEMS_SAID);
    }
    tip
}

impl Builder<'_> {
    /// Lays out the diagram that `code` describes at `(x, y)`, as large as it is or as fits
    /// `width`; returns its height. `None` when `code` is no diagram that is drawn here, or one
    /// with nothing in it.
    fn diagram(&mut self, code: &str, x: f32, y: f32, width: f32) -> Option<f32> {
        let diagram = atroxabot_diagram::parse(code)?;
        let room = (width - 2.0 * CODE_PAD).max(1.0);
        let scene = diagram.layout(&Measurer { fonts: self.fonts, scale: self.scale }, room);
        if scene.items.is_empty() || scene.width <= 0.0 {
            return None;
        }
        let zoom = (room / scene.width).clamp(DIAGRAM_SMALLEST, 1.0);
        let picture = Drawing::new(self.fonts, self.scale, &scene, zoom);
        let content_w = picture.size.0 + 2.0 * CODE_PAD;
        // Room for the scrollbar when the diagram is wider than the frame.
        let bar = if content_w > width { 8.0 } else { 0.0 };
        let h = CODE_HEADER + picture.size.1 + 2.0 * CODE_PAD + bar;
        let index = self.codes;
        self.codes += 1;
        self.decos.push(DecoPiece {
            x,
            y,
            deco: Deco::Diagram {
                w: width,
                h,
                content_w,
                name: diagram.kind.name(),
                problems: diagram.problems.into_iter().map(|problem| (problem.line, problem.text)).collect(),
                source: code.to_owned(),
                index,
                picture,
            },
        });
        Some(h)
    }

    /// [`with_files`], from the folder this document's files are found from.
    fn with_files(&self, inline: &Inline) -> Option<Inline> {
        with_files(inline, self.folder)
    }

    fn inline(&self, inline: &Inline, style: Style, width: f32, base_ink: u8) -> TextLayout {
        let base = Run { ink: base_ink, ..Run::plain(style.font) };
        let mut spans: Vec<(Range<usize>, Run)> = Vec::with_capacity(inline.spans.len() * 2 + 1);
        let mut at = 0;
        let plain = |spans: &mut Vec<(Range<usize>, Run)>, range: Range<usize>| {
            if !range.is_empty() && base != Run::plain(style.font) {
                spans.push((range, base));
            }
        };
        for (range, mark) in &inline.spans {
            plain(&mut spans, at..range.start);
            let font = if mark.code {
                FontId::MONO
            } else if mark.strong || style.font == FontId::SEMIBOLD {
                FontId::SEMIBOLD
            } else if mark.emphasis {
                FontId::ITALIC
            } else {
                style.font
            };
            let mut decoration = 0;
            if mark.code {
                decoration |= BACKGROUND;
            }
            // Another session of the app's is no page elsewhere: its name stands out as a name does.
            let target = usize::from(mark.link).checked_sub(1).and_then(|link| inline.links.get(link));
            let session = target.is_some_and(|link| link.starts_with("session:"));
            let font = if session { FontId::SEMIBOLD } else { font };
            if mark.link != 0 && !session {
                decoration |= UNDERLINE;
            }
            if mark.strike {
                decoration |= STRIKE;
            }
            let ink = if session {
                base_ink
            } else if mark.link != 0 {
                INK_LINK
            } else if mark.code {
                INK_CODE
            } else {
                base_ink
            };
            let size = if mark.code { 0.88 } else { 1.0 };
            spans.push((range.clone(), Run { font, size, ink, decoration, link: mark.link }));
            at = range.end;
        }
        plain(&mut spans, at..inline.text.len());
        TextLayout::rich(self.fonts, &inline.text, &spans, style, Some(width), self.scale)
    }

    fn text(&mut self, x: f32, y: f32, layout: TextLayout, inline: &Inline, sep: &'static str) -> f32 {
        let h = layout.height();
        self.texts.push(TextPiece {
            x,
            y,
            layout,
            text: inline.text.clone(),
            sep,
            links: inline.links.clone(),
            code: None,
        });
        h
    }

    /// Lays out `block` at `(x, y)`; returns its height.
    fn block(&mut self, block: &Block, x: f32, y: f32, width: f32, ink: u8, sep: &'static str) -> f32 {
        match block {
            Block::Paragraph(inline) => {
                let linked = self.with_files(inline);
                let inline = linked.as_ref().unwrap_or(inline);
                let layout = self.inline(inline, theme::BODY, width, ink);
                self.text(x, y, layout, inline, sep)
            }
            Block::Heading { level, text } => {
                let size = match level {
                    1 => 22.0,
                    2 => 19.0,
                    3 => 16.5,
                    _ => 15.0,
                };
                // Headings get extra air above, unless they open the document.
                let above = if y > 0.0 { 6.0 } else { 0.0 };
                let linked = self.with_files(text);
                let text = linked.as_ref().unwrap_or(text);
                let layout = self.inline(text, Style::semibold(size), width, ink);
                above + self.text(x, y + above, layout, text, sep)
            }
            Block::Code { lang, code, closed } => {
                // A diagram is drawn once all of its text is there; until then, and when it is
                // of no kind that is drawn here, it is the code it is.
                if *closed
                    && lang == "mermaid"
                    && let Some(h) = self.diagram(code, x, y, width)
                {
                    return h;
                }
                let spans: Vec<(Range<usize>, Run)> = highlight::highlight(lang, code)
                    .into_iter()
                    .map(|(range, token)| {
                        let slot = match token {
                            Token::Keyword => 0,
                            Token::String => 1,
                            Token::Number => 2,
                            Token::Comment => 3,
                            Token::Function => 4,
                            Token::Type => 5,
                        };
                        (range, Run { ink: INK_SYNTAX + slot, ..Run::plain(FontId::MONO) })
                    })
                    .collect();
                // Code never wraps: lines keep their shape and the block scrolls.
                let layout = TextLayout::rich(self.fonts, code, &spans, CODE_STYLE, None, self.scale);
                let content_w = layout.width() + 2.0 * CODE_PAD;
                // Room for the scrollbar when the code is wider than the frame.
                let bar = if content_w > width { 6.0 } else { 0.0 };
                let h = CODE_HEADER + layout.height() + 2.0 * CODE_PAD - 4.0 + bar;
                let index = self.codes;
                self.decos.push(DecoPiece {
                    x,
                    y,
                    deco: Deco::Code { w: width, h, content_w, lang: lang.clone(), code: code.clone(), index },
                });
                self.codes += 1;
                let piece = TextPiece {
                    x: x + CODE_PAD,
                    y: y + CODE_HEADER + CODE_PAD - 2.0,
                    layout,
                    text: code.clone(),
                    sep,
                    links: Vec::new(),
                    code: Some((index, width)),
                };
                self.texts.push(piece);
                h
            }
            Block::Quote(blocks) => {
                // Quotes render their text muted unless already coloured.
                let ink = if ink == INK_TEXT { INK_MUTED } else { ink };
                let h = self.blocks(blocks, x + 16.0, y, width - 16.0, ink, sep, BLOCK_GAP);
                self.decos.push(DecoPiece { x, y, deco: Deco::QuoteBar { h } });
                h
            }
            Block::List { start, items } => {
                let mut h = 0.0;
                for (n, item) in items.iter().enumerate() {
                    if n > 0 {
                        h += ITEM_GAP;
                    }
                    let item_y = y + h;
                    let item_sep = if n == 0 { sep } else { "\n" };
                    let indent = if item.task.is_some() { LIST_INDENT + 2.0 } else { LIST_INDENT };
                    match (item.task, start) {
                        (Some(checked), _) => {
                            self.decos.push(DecoPiece { x: x + 2.0, y: item_y, deco: Deco::Checkbox { checked } });
                        }
                        (None, Some(first)) => {
                            let marker = TextLayout::new(
                                self.fonts,
                                &format!("{}.", first + n as u64),
                                theme::BODY,
                                None,
                                self.scale,
                            );
                            let mx = x + LIST_INDENT - 7.0 - marker.width();
                            self.decos.push(DecoPiece { x: mx, y: item_y, deco: Deco::Marker(marker) });
                        }
                        (None, None) => {
                            let marker = TextLayout::new(self.fonts, "•", theme::BODY, None, self.scale);
                            self.decos.push(DecoPiece { x: x + 7.0, y: item_y, deco: Deco::Marker(marker) });
                        }
                    }
                    h += self
                        .blocks(&item.blocks, x + indent, item_y, width - indent, ink, item_sep, ITEM_GAP + 2.0)
                        .max(18.0);
                }
                h
            }
            Block::Rule => {
                self.decos.push(DecoPiece { x, y: y + 8.0, deco: Deco::Rule { w: width } });
                17.0
            }
            Block::Table { align, header, rows } => self.table(x, y, width, align, header, rows, ink, sep),
            Block::Pictures(pictures) => self.pictures(pictures, x, y, width, ink, sep),
        }
    }

    /// Lays out a paragraph's pictures at `(x, y)`; returns their height.
    /// Those on disk sit side by side at their own proportions, a row as
    /// tall as fills the width (at most [`PICTURE_HEIGHT`], and no picture
    /// larger than it is), and as many to a row as keeps it [`PICTURE_ROW`]
    /// tall. One that is not on disk stands as where it was looked for
    /// (online, as a link to it), or as nothing when only a code span named
    /// it, whose text says it already.
    fn pictures(&mut self, pictures: &[Picture], x: f32, y: f32, width: f32, ink: u8, sep: &'static str) -> f32 {
        let mut h = 0.0;
        let mut sep = sep;
        let mut shown = Vec::new();
        for picture in pictures {
            if let Some(path) = on_disk(&picture.src, self.folder) {
                shown.push(path);
                continue;
            }
            if picture.named {
                continue;
            }
            let online = picture.src.starts_with("https://") || picture.src.starts_with("http://");
            // Online, what it shows, as a link; on disk, where it was looked for.
            let text = if online && !picture.alt.is_empty() { picture.alt.clone() } else { picture.src.clone() };
            let mark =
                if online { Mark { link: 1, ..Mark::default() } } else { Mark { code: true, ..Mark::default() } };
            let links = if online { vec![picture.src.clone()] } else { Vec::new() };
            let words = Inline { spans: vec![(0..text.len(), mark)], text, links };
            if h > 0.0 {
                h += ITEM_GAP;
            }
            let layout = self.inline(&words, theme::BODY, width, ink);
            h += self.text(x, y + h, layout, &words, sep);
            sep = "\n";
        }
        if shown.is_empty() {
            return h;
        }
        if h > 0.0 {
            h += BLOCK_GAP;
        }
        // A window shrunk to almost nothing leaves less than no room (its margins are wider than it):
        // a picture is then a pixel wide, never a width that does not exist.
        let width = width.max(1.0);
        // Each picture's own size (one whose header says none, as a large photograph), and the most
        // it is shown at: no larger than it is, nor than a thumbnail is decoded at.
        let most = MAX_THUMB as f32 / self.scale;
        let sizes: Vec<(f32, f32)> = shown
            .iter()
            .map(|path| {
                let (w, h) = picture_size(Path::new(path)).unwrap_or((4000, 3000));
                (w as f32 / self.scale, h as f32 / self.scale)
            })
            .collect();
        let tallest: Vec<f32> = sizes.iter().map(|&(w, h)| h.min(most).min(most * h / w)).collect();
        let mut start = 0;
        while start < shown.len() {
            let mut end = start + 1;
            let mut row_h = row_height(&sizes[start..end], &tallest[start..end], width);
            while end < shown.len() {
                let wider = row_height(&sizes[start..=end], &tallest[start..=end], width);
                if !(start..=end).all(|i| wider.min(tallest[i]) >= PICTURE_ROW.min(tallest[i])) {
                    break;
                }
                (end, row_h) = (end + 1, wider);
            }
            if start > 0 {
                h += PICTURE_GAP;
            }
            let (mut left, mut row_bottom) = (x, 0.0f32);
            for i in start..end {
                let (natural_w, natural_h) = sizes[i];
                let mut ph = row_h.min(tallest[i]);
                if ph < natural_h {
                    ph = (ph / PICTURE_STEP).floor().max(1.0) * PICTURE_STEP;
                }
                let pw = (ph * natural_w / natural_h).round().clamp(1.0, width);
                let deco = Deco::Picture { path: shown[i].clone(), w: pw, h: ph.round() };
                self.decos.push(DecoPiece { x: left, y: y + h, deco });
                left += pw + PICTURE_GAP;
                row_bottom = row_bottom.max(ph.round());
            }
            h += row_bottom;
            start = end;
        }
        h
    }

    /// Stacks `blocks` vertically; returns their total height.
    #[allow(clippy::too_many_arguments, reason = "internal layout helper; a struct would only rename the arguments")]
    fn blocks(&mut self, blocks: &[Block], x: f32, y: f32, width: f32, ink: u8, sep: &'static str, gap: f32) -> f32 {
        let mut h = 0.0;
        for (i, block) in blocks.iter().enumerate() {
            let before = if i > 0 { gap } else { 0.0 };
            let height = self.block(block, x, y + h + before, width, ink, if i == 0 { sep } else { "\n\n" });
            // A block that shows nothing (pictures that are not there) takes no room.
            if height > 0.0 {
                h += before + height;
            }
        }
        h
    }

    #[allow(clippy::too_many_arguments, reason = "internal layout helper; a struct would only rename the arguments")]
    fn table(
        &mut self,
        x: f32,
        y: f32,
        width: f32,
        align: &[ColumnAlign],
        header: &[Inline],
        rows: &[Vec<Inline>],
        ink: u8,
        sep: &'static str,
    ) -> f32 {
        const PAD: (f32, f32) = (10.0, 7.0);
        let style = Style::regular(13.5);
        let columns = header.len().max(1);
        let all_rows = || std::iter::once(header).chain(rows.iter().map(Vec::as_slice));
        // Natural width of each column, then shrink the widest to fit.
        let mut natural = vec![0.0f32; columns];
        for row in all_rows() {
            for (c, cell) in row.iter().enumerate().take(columns) {
                let w = TextLayout::new(self.fonts, &cell.text, style, None, self.scale).width();
                natural[c] = natural[c].max(w + 2.0 * PAD.0 + 1.0);
            }
        }
        let widths = fit_columns(&natural, width);

        let mut cols = vec![0.0];
        for w in &widths {
            cols.push(cols.last().copied().unwrap_or(0.0) + w);
        }
        let mut row_y = vec![0.0];
        for (r, row) in all_rows().enumerate() {
            let top = row_y.last().copied().unwrap_or(0.0);
            let cell_style = if r == 0 { Style { font: FontId::SEMIBOLD, ..style } } else { style };
            let mut row_h = 0.0f32;
            for (c, cell) in row.iter().enumerate().take(columns) {
                let inner = widths[c] - 2.0 * PAD.0;
                let linked = self.with_files(cell);
                let cell = linked.as_ref().unwrap_or(cell);
                let layout = self.inline(cell, cell_style, inner, ink);
                let offset = match align.get(c) {
                    Some(ColumnAlign::Center) => ((inner - layout.width()) * 0.5).max(0.0),
                    Some(ColumnAlign::Right) => (inner - layout.width()).max(0.0),
                    _ => 0.0,
                };
                row_h = row_h.max(layout.height());
                let cell_sep = match (r, c) {
                    (0, 0) => sep,
                    (_, 0) => "\n",
                    _ => "\t",
                };
                self.text(x + cols[c] + PAD.0 + offset.round(), y + top + PAD.1, layout, cell, cell_sep);
            }
            row_y.push(top + row_h + 2.0 * PAD.1);
        }
        let h = row_y.last().copied().unwrap_or(0.0);
        self.decos.push(DecoPiece { x, y, deco: Deco::Table { cols, rows: row_y } });
        h
    }
}

/// The part of a code block's frame its text shows through.
fn code_window(origin: (f32, f32), piece: &TextPiece, frame_w: f32) -> Rect {
    Rect::new(origin.0 + piece.x - CODE_PAD + 1.0, origin.1 + piece.y - 4.0, frame_w - 2.0, piece.layout.height() + 8.0)
}

/// Scrolls a code block sideways (wheel, trackpad or its scrollbar) and draws
/// the scrollbar along the bottom of `body`. `state` is the block's scroll,
/// the document's drag (block number and scroll at the press) and the
/// block's number.
fn scroll_code(
    p: &mut Painter,
    ui: &mut crate::ui::Ui,
    body: Rect,
    content_w: f32,
    state: (&mut f32, &mut Option<(usize, f32)>, usize),
    interactive: bool,
) {
    let (scroll, drag, index) = state;
    let max = content_w - body.w;
    if interactive && ui.hovered(body) && ui.scroll_x != 0.0 {
        *scroll += ui.scroll_x;
        ui.scroll_x = 0.0;
    }
    let track = Rect::new(body.x + 6.0, body.bottom() - 9.0, body.w - 12.0, 6.0);
    let thumb_w = (track.w * body.w / content_w).max(24.0);
    // Easier to grab than it looks.
    let grab = Rect::new(track.x, track.y - 4.0, track.w, track.h + 6.0);
    let over = interactive && ui.hovered(grab);
    if over {
        ui.cursor = winit::window::CursorIcon::Pointer;
        if ui.pressed {
            *drag = Some((index, *scroll));
        }
    }
    let dragging = drag.is_some_and(|(i, _)| i == index);
    if dragging {
        if ui.down {
            let start = drag.map_or(0.0, |(_, s)| s);
            *scroll = start + (ui.mouse.0 - ui.press_pos.0) * max / (track.w - thumb_w).max(1.0);
            // Keep the pointer cursor so a drag never turns into a text selection.
            ui.cursor = winit::window::CursorIcon::Pointer;
        } else {
            *drag = None;
        }
    }
    *scroll = scroll.clamp(0.0, max);
    let t = p.theme;
    let alpha = if over || dragging {
        0.3
    } else if ui.hovered(body) {
        0.16
    } else {
        0.08
    };
    let thumb = Rect::new(track.x + (track.w - thumb_w) * (*scroll / max), track.y + 1.0, thumb_w, 4.0);
    p.rect(thumb, fade(t.text, alpha), 2.0);
}

/// The file a picture's `src` names, when it is one on this computer the
/// app shows: a PNG, JPEG or WebP that [`local_file`] finds.
fn on_disk(src: &str, folder: &Path) -> Option<String> {
    let path = local_file(src, folder)?;
    is_picture(&path).then(|| path.to_string_lossy().into_owned())
}

/// Whether `path` is a picture the app shows itself: a PNG, JPEG or WebP
/// file that is there.
#[must_use]
pub fn is_picture(path: &Path) -> bool {
    let extension = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    matches!(extension.as_deref(), Some("png" | "jpg" | "jpeg" | "webp")) && path.is_file()
}

/// The file or folder on this computer that a reply's link (or code span)
/// names, when it is there: a path (from `folder` when it is relative, from
/// the home folder after `~/`) or a `file:` URL. What follows a file's name
/// to point into it is let go when the name alone is what is there: a
/// `#fragment`, a `?query`, or a line (`main.rs:12`, `main.rs:12:5`).
/// On Windows a path as Git Bash writes it (`/c/project/plan.md`) is the
/// drive's, when nothing is there as written.
/// Never a path on the network (`\\host\share`): only looking one up would
/// hand the user's sign-in to that host, and a reply's words may come from
/// a page the agent read.
#[must_use]
pub fn local_file(src: &str, folder: &Path) -> Option<PathBuf> {
    let src = src.trim();
    let named = match src.strip_prefix("file://") {
        Some(url) => {
            // Only `file:///x` and `file://localhost/x`: any other host is another computer.
            let path = url.strip_prefix("localhost").unwrap_or(url);
            if !path.starts_with('/') {
                return None;
            }
            // `file:///C:/x.png` is the path `C:/x.png`.
            let drive = path.as_bytes().get(2) == Some(&b':') && path.as_bytes()[1].is_ascii_alphabetic();
            if drive { &path[1..] } else { path }
        }
        None if src.contains("://") || src.starts_with("mailto:") => return None,
        None => src,
    };
    if named.is_empty() || named.starts_with('#') {
        return None;
    }
    let on_network = |name: &str| name.len() > 1 && name.bytes().take(2).all(|b| matches!(b, b'/' | b'\\'));
    let found = |name: &str| -> Option<PathBuf> {
        let at_home = name.strip_prefix("~/").or_else(|| name.strip_prefix("~\\"));
        // Joined to a folder, a path on the network takes its place.
        if on_network(at_home.unwrap_or(name)) {
            return None;
        }
        let path = match at_home {
            Some(rest) => std::env::home_dir().map(|home| home.join(rest)),
            None if Path::new(name).is_absolute() => Some(PathBuf::from(name)),
            None if folder.as_os_str().is_empty() => None,
            None => Some(folder.join(name)),
        };
        path.filter(|path| path.exists()).or_else(|| on_drive(name).filter(|path| path.exists()))
    };
    // As written, then without what points into the file; each as it is and percent-decoded.
    let bare = named.split(['#', '?']).next().unwrap_or(named);
    let lineless = without_line(bare);
    let mut tried: Vec<&str> = Vec::with_capacity(3);
    for name in [named, bare, lineless] {
        if name.is_empty() || tried.contains(&name) {
            continue;
        }
        tried.push(name);
        if let Some(path) = found(name) {
            return Some(path);
        }
        if let Some(decoded) = decode_percent(name).filter(|decoded| decoded != name)
            && let Some(path) = found(&decoded)
        {
            return Some(path);
        }
    }
    None
}

/// The path Git Bash writes as `name` on Windows, where `/c/project` is
/// `C:\project`: an agent that works in that shell names its files so.
/// `None` elsewhere, and for a name that is no such path. Never a drive
/// alone: `/c` in a reply is a switch of a command far more often.
fn on_drive(name: &str) -> Option<PathBuf> {
    let rest = name.strip_prefix('/').filter(|_| cfg!(target_os = "windows"))?;
    let (drive, below) = rest.split_once('/').filter(|(_, below)| !below.is_empty())?;
    let letter = drive.chars().next().filter(|letter| drive.len() == 1 && letter.is_ascii_alphabetic())?;
    Some(PathBuf::from(format!("{}:\\{below}", letter.to_ascii_uppercase())))
}

/// `name` without a line (and column) after it: `main.rs:12:5` is
/// `main.rs`. A drive's colon (`C:`) stays.
fn without_line(name: &str) -> &str {
    let mut name = name;
    for _ in 0..2 {
        match name.rsplit_once(':') {
            Some((before, line))
                if !before.is_empty() && !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit()) =>
            {
                name = before;
            }
            _ => break,
        }
    }
    name
}

/// `inline` with each file or folder it names that is found from `folder`
/// made a link to it, or `None` when it names none that is there: a code
/// span that is a name, and in the running text a path as it was written
/// out ([`written_out`]). Each is looked for once, as the block is laid
/// out; a link's target is the whole path, so a click needs no folder to
/// find it. What is a link already stays the link it is.
fn with_files(inline: &Inline, folder: &Path) -> Option<Inline> {
    // Every stretch of the text in turn: what has a mark, and the plain words between.
    let mut parts: Vec<(Range<usize>, Mark)> = Vec::with_capacity(inline.spans.len() * 2 + 1);
    let mut at = 0;
    for (range, mark) in &inline.spans {
        parts.push((at..range.start, Mark::default()));
        parts.push((range.clone(), *mark));
        at = range.end;
    }
    parts.push((at..inline.text.len(), Mark::default()));

    let mut found: Vec<(Range<usize>, PathBuf)> = Vec::new();
    let mut looked = 0;
    for (range, mark) in &parts {
        if mark.link != 0 || range.is_empty() {
            continue;
        }
        if mark.code {
            let named = inline.text.get(range.clone()).filter(|text| names_file(text));
            if let Some(path) = named.and_then(|text| local_file(text, folder)) {
                found.push((range.clone(), path));
            }
        } else {
            written_out(&inline.text, range.clone(), folder, &mut looked, &mut found);
        }
    }
    if found.is_empty() {
        return None;
    }
    // The same text, with what was found cut out of the stretch it is in as a link.
    let mut out = Inline {
        text: inline.text.clone(),
        spans: Vec::with_capacity(inline.spans.len() + 2 * found.len()),
        links: inline.links.clone(),
    };
    let keep = |spans: &mut Vec<(Range<usize>, Mark)>, range: Range<usize>, mark: Mark| {
        if !range.is_empty() && mark != Mark::default() {
            spans.push((range, mark));
        }
    };
    let mut found = found.into_iter().peekable();
    for (range, mark) in parts {
        let mut from = range.start;
        while let Some((hit, path)) = found.next_if(|(hit, _)| hit.start < range.end) {
            keep(&mut out.spans, from..hit.start, mark);
            out.links.push(path.to_string_lossy().into_owned());
            let link = u16::try_from(out.links.len()).unwrap_or(u16::MAX);
            keep(&mut out.spans, hit.clone(), Mark { link, ..mark });
            from = hit.end;
        }
        keep(&mut out.spans, from..range.end, mark);
    }
    Some(out)
}

/// What stands around a name in a sentence and is no part of it.
const BEFORE_NAME: [char; 8] = ['(', '[', '{', '<', '"', '\'', '\u{201c}', '\u{2018}'];
const AFTER_NAME: [char; 14] = ['.', ',', ';', ':', '!', '?', ')', ']', '}', '>', '"', '\'', '\u{201d}', '\u{2019}'];

/// The files and folders that the running text `text[within]` writes out
/// and that are found from `folder`, added to `found` with where each
/// stands: a word that could be a name ([`names_file`]: `docs/plan.md`,
/// `Cargo.toml`), without the punctuation of the sentence around it. A
/// path written from its root (`C:\Users\me\My Files\plan.md`, `~/notes`,
/// `/usr/share/doc`) may run on over the blanks in its folders' names: the
/// shortest that is there is it, and it is looked for only under a folder
/// that is there. Only what is there is a name, so a word is looked for on
/// disk: at most [`NAMES_LOOKED_FOR`] times in a block (`looked` counts
/// them), and never for a word that cannot be one. A word that starts at
/// the root without being such a path (`/users`, `\Windows`, `\n`) is none.
fn written_out(
    text: &str,
    within: Range<usize>,
    folder: &Path,
    looked: &mut usize,
    found: &mut Vec<(Range<usize>, PathBuf)>,
) {
    let Some(part) = text.get(within.clone()) else { return };
    let mut at = 0;
    while *looked < NAMES_LOOKED_FOR {
        // The next word, without what opens a bracket or a quote before it.
        let Some(start) = part[at..].find(|c: char| !c.is_whitespace()).map(|blank| at + blank) else { return };
        let word_end = part[start..].find(char::is_whitespace).map_or(part.len(), |len| start + len);
        at = word_end;
        let word = part[start..word_end].trim_start_matches(BEFORE_NAME);
        let start = word_end - word.len();
        if !word.contains(['/', '\\', '.']) {
            continue;
        }
        let rooted = from_root(word);
        // Where the name may end: with its word, and from a root with each of the next few on its line.
        let mut ends = [word_end; WORDS_ON + 1];
        let mut count = 1;
        while rooted && count <= WORDS_ON {
            let Some(next) =
                part[ends[count - 1]..].strip_prefix(' ').filter(|next| !next.starts_with(char::is_whitespace))
            else {
                break;
            };
            if next.is_empty() {
                break;
            }
            ends[count] = ends[count - 1] + 1 + next.find(char::is_whitespace).unwrap_or(next.len());
            count += 1;
        }
        for (longer, &end) in ends[..count].iter().enumerate() {
            if *looked >= NAMES_LOOKED_FOR {
                return;
            }
            let name = part[start..end].trim_end_matches(AFTER_NAME);
            let could_be = if rooted { rooted_name(name) } else { names_file(name) && !name.starts_with(['/', '\\']) };
            if could_be {
                *looked += 1;
                if let Some(path) = local_file(name, folder) {
                    let from = within.start + start;
                    found.push((from..from + name.len(), path));
                    at = start + name.len();
                    break;
                }
            }
            // The word alone is not there. It is the start of a longer name only when the
            // folder it would be in is there: what follows is then looked at, and else not.
            if longer == 0 && count > 1 {
                let under = word.rfind(['/', '\\']).map(|slash| &word[..=slash]);
                *looked += 1;
                if under.is_none_or(|under| local_file(under, folder).is_none()) {
                    break;
                }
            }
        }
    }
}

/// Whether `word` starts a path written from its root: a drive (`C:\`,
/// `C:/`), the home folder (`~/`), or the root itself with a folder under
/// it (`/usr/bin`, and `/c/project` as Git Bash names a drive). Not `/users`
/// alone, which is a page of a site or a command far more often than a
/// folder, and never another computer (`//host`).
fn from_root(word: &str) -> bool {
    let bytes = word.as_bytes();
    let slash = |at: usize| matches!(bytes.get(at), Some(b'/' | b'\\'));
    let drive = bytes.first().is_some_and(u8::is_ascii_alphabetic) && bytes.get(1) == Some(&b':') && slash(2);
    let home = bytes.first() == Some(&b'~') && slash(1);
    let root = bytes.first() == Some(&b'/')
        && word[1..].split_once('/').is_some_and(|(first, below)| !first.is_empty() && !below.is_empty());
    drive || home || root
}

/// Whether `name`, which starts at a root ([`from_root`]), could be a path
/// in full: any folder's name, blanks and brackets too (`C:\Program Files
/// (x86)\App`), but nothing no path holds.
fn rooted_name(name: &str) -> bool {
    name.len() <= 400 && !name.contains(['<', '>', '"', '|', '*', '`', '\n', '\t']) && from_root(name)
}

/// Whether a code span's text could be the name of a file or folder: a
/// path (with a slash) or a name with an extension, and nothing a path
/// does not hold. Only these are looked for on disk, so that a code span
/// of code costs nothing.
fn names_file(text: &str) -> bool {
    let name = without_line(text.split(['#', '?']).next().unwrap_or(text));
    if name.is_empty() || name.len() > 400 || name.starts_with('-') || name.contains("::") || name.contains("://") {
        return false;
    }
    if name.contains(['(', ')', '<', '>', '{', '}', '[', ']', '"', '\'', '|', '*', '=', ',', ';', '`', '$', '\n', '\t'])
    {
        return false;
    }
    let slashed = name.contains(['/', '\\']);
    // A space is in a path's folder names, never in a word with a dot.
    if name.contains(' ') && !slashed {
        return false;
    }
    // An extension has a letter: `1.5` and `0.1.17` are numbers. A name may be all extension (`.env`).
    let dotted = name.rsplit_once('.').is_some_and(|(_, extension)| {
        (1..=10).contains(&extension.len())
            && extension.bytes().all(|b| b.is_ascii_alphanumeric())
            && extension.bytes().any(|b| b.is_ascii_alphabetic())
    });
    (slashed && !name.trim_matches(['.', '/', '\\']).is_empty()) || dotted
}

/// The height a row of pictures of `sizes` (their own widths and heights)
/// is shown at to fill `room`, each no taller than its `tallest`: those that
/// reach theirs keep it, and the others share what is left. Never over
/// [`PICTURE_HEIGHT`].
fn row_height(sizes: &[(f32, f32)], tallest: &[f32], room: f32) -> f32 {
    let room = room - PICTURE_GAP * sizes.len().saturating_sub(1) as f32;
    let aspect = |i: usize| sizes[i].0 / sizes[i].1.max(1.0);
    let mut held = vec![false; sizes.len()];
    loop {
        let taken: f32 = (0..sizes.len()).filter(|&i| held[i]).map(|i| tallest[i] * aspect(i)).sum();
        let open: f32 = (0..sizes.len()).filter(|&i| !held[i]).map(aspect).sum();
        if open <= 0.0 {
            return PICTURE_HEIGHT;
        }
        let h = ((room - taken) / open).min(PICTURE_HEIGHT);
        let reached: Vec<usize> = (0..sizes.len()).filter(|&i| !held[i] && tallest[i] < h).collect();
        if reached.is_empty() {
            return h;
        }
        for i in reached {
            held[i] = true;
        }
    }
}

/// The width and height of the picture at `path` in pixels, from its
/// header; read once for each time the file is written.
fn picture_size(path: &Path) -> Option<(u32, u32)> {
    type Sizes = HashMap<(PathBuf, SystemTime), Option<(u32, u32)>>;
    static SIZES: LazyLock<Mutex<Sizes>> = LazyLock::new(Mutex::default);
    let written = fs::metadata(path).and_then(|meta| meta.modified()).ok()?;
    let key = (path.to_path_buf(), written);
    if let Some(size) = SIZES.lock().ok()?.get(&key) {
        return *size;
    }
    let mut head = Vec::new();
    fs::File::open(path).and_then(|file| file.take(PICTURE_HEAD).read_to_end(&mut head)).ok()?;
    let size = atroxabot_core::picture::dimensions(&head).filter(|&(w, h)| w > 0 && h > 0);
    if let Ok(mut sizes) = SIZES.lock() {
        // A bound on what is remembered: a long session's pictures, not every file ever shown.
        if sizes.len() >= 512 {
            sizes.clear();
        }
        sizes.insert(key, size);
    }
    size
}

/// A URL's path with its `%XX` escapes decoded; `None` when they are not UTF-8.
fn decode_percent(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// Column widths: natural where everything fits, otherwise narrow columns
/// keep their width and the rest share what remains (at least 60 px each).
fn fit_columns(natural: &[f32], available: f32) -> Vec<f32> {
    let total: f32 = natural.iter().sum();
    if total <= available {
        return natural.to_vec();
    }
    let mut widths = natural.to_vec();
    let mut open: Vec<usize> = (0..natural.len()).collect();
    let mut remaining = available;
    loop {
        let fair = (remaining / open.len().max(1) as f32).max(60.0);
        let (fixed, rest): (Vec<usize>, Vec<usize>) = open.iter().partition(|&&c| natural[c] <= fair);
        if fixed.is_empty() {
            for c in rest {
                widths[c] = fair.floor();
            }
            return widths;
        }
        for &c in &fixed {
            remaining -= natural[c];
        }
        open = rest;
        if open.is_empty() {
            return widths;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`Doc::markdown_in`] with no folder: only what is named from the root of the disk is found.
    fn markdown(fonts: &Fonts, src: &str, width: f32, previous: Option<Doc>) -> Doc {
        Doc::markdown_in(fonts, src, (width, 1.0), INK_TEXT, Path::new(""), previous)
    }

    fn doc(src: &str) -> Doc {
        markdown(&Fonts::load(), src, 400.0, None)
    }

    /// A folder that is there, with pictures and a page in it.
    fn assets_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("assets")
    }

    #[test]
    fn builds_pieces_in_reading_order() {
        let d = doc(
            "# Title\n\nSome **bold** text.\n\n- one\n- two\n\n```rust\nfn main() {}\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |",
        );
        let texts: Vec<&str> = d.texts.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(texts, ["Title", "Some bold text.", "one", "two", "fn main() {}", "a", "b", "1", "2"]);
        assert!(d.texts.windows(2).all(|w| w[0].y <= w[1].y + 0.01));
        assert!(d.height > 200.0);
        assert_eq!(d.code(0), Some("fn main() {}"));
    }

    #[test]
    fn a_diff_washes_what_was_added_and_removed() {
        let fonts = Fonts::load();
        let style = Style::mono(12.5);
        let lines = [
            (DiffKind::Context, "a"),
            (DiffKind::Removed, "b"),
            (DiffKind::Removed, "c"),
            (DiffKind::Added, "d"),
            (DiffKind::Note, "… 3 more lines"),
        ];
        let d = Doc::diff(&fonts, &lines.map(|(kind, line)| (kind, line.to_owned())), style, 400.0, 1.0);
        assert_eq!(d.texts[0].text, " a\n-b\n-c\n+d\n… 3 more lines");
        let washes = |doc: &Doc| -> Vec<(bool, f32, f32)> {
            let wash = |piece: &DecoPiece| match piece.deco {
                Deco::Wash { h, added, .. } => Some((added, piece.y, h)),
                _ => None,
            };
            doc.decos.iter().filter_map(wash).collect()
        };
        // The two removed lines share a wash; the lines both have, and the note, have none.
        let row = d.texts[0].layout.line_height();
        assert_eq!(washes(&d), [(false, row, 2.0 * row), (true, 3.0 * row, row)]);
        assert!((d.height - 5.0 * row).abs() < 0.5 && d.fits(400.0, 1.0));
        // A line too long for the width wraps, and its wash goes with every row of it.
        let long = Doc::diff(&fonts, &[(DiffKind::Added, "x".repeat(200))], style, 300.0, 1.0);
        let rows = long.texts[0].layout.line_count();
        assert!(rows > 1);
        assert_eq!(washes(&long), [(true, 0.0, rows as f32 * row)]);
        // A tab takes four columns, a carriage return none; no lines are no height.
        let tabbed = Doc::diff(&fonts, &[(DiffKind::Context, "\tx\r".to_owned())], style, 300.0, 1.0);
        assert_eq!(tabbed.texts[0].text, "     x");
        assert!(washes(&Doc::diff(&fonts, &[], style, 300.0, 1.0)).is_empty());
    }

    #[test]
    fn a_quote_mutes_what_it_emphasises() {
        use crate::text::{Align, GlyphAtlas};
        let fonts = Fonts::load();
        // The inks a piece draws its glyphs in, one of each.
        let inks = |piece: &TextPiece| -> Vec<u8> {
            let mut inks = Vec::new();
            let seen = [0.0, 0.0, 1000.0, 1000.0];
            let placed =
                piece.layout.place(&fonts, &mut GlyphAtlas::default(), (0.0, 0.0), (Align::Left, 0.0), seen, |g| {
                    if !inks.contains(&g.ink) {
                        inks.push(g.ink);
                    }
                });
            assert!(placed);
            inks
        };
        let d =
            markdown(&fonts, "plain *soft* **strong** ***both***\n\n> plain *soft* **strong** ***both***", 600.0, None);
        assert_eq!(d.texts[0].text, d.texts[1].text);
        assert_eq!(inks(&d.texts[0]), [INK_TEXT]);
        // Emphasis in a quote is as quiet as the quote, not as bright as the text around the quote.
        assert_eq!(inks(&d.texts[1]), [INK_MUTED]);
        // A link and code keep their own ink there.
        let d = markdown(&fonts, "> see *[the page](https://example.com)* and `code`", 600.0, None);
        assert_eq!(inks(&d.texts[0]), [INK_MUTED, INK_LINK, INK_CODE]);
    }

    #[test]
    fn selection_text_uses_separators() {
        let d = doc("Para one.\n\n- a\n- b\n\n| x | y |\n|---|---|\n| 1 | 2 |");
        assert_eq!(d.text_between((0, 5), d.end()), "one.\n\na\nb\n\nx\ty\n1\t2");
        assert_eq!(d.word((0, 1)), 0..4);
    }

    #[test]
    fn streaming_rebuild_reuses_unchanged_blocks() {
        let fonts = Fonts::load();
        let first = markdown(&fonts, "Intro paragraph.\n\nSecond", 400.0, None);
        let intro_y = first.texts[0].y;
        let next = markdown(&fonts, "Intro paragraph.\n\nSecond part grows", 400.0, Some(first));
        assert_eq!(next.texts.len(), 2);
        assert!((next.texts[0].y - intro_y).abs() < f32::EPSILON);
        assert_eq!(next.texts[1].text, "Second part grows");
        // Same result as building from scratch.
        let fresh = markdown(&fonts, "Intro paragraph.\n\nSecond part grows", 400.0, None);
        assert!((fresh.height - next.height).abs() < 0.01);
    }

    #[test]
    fn hit_finds_the_nearest_piece() {
        let d = doc("First line.\n\nSecond line.");
        let second = &d.texts[1];
        assert_eq!(d.hit(1.0, second.y + 2.0).map(|p| p.0), Some(1));
        assert_eq!(d.hit(1.0, -50.0), Some((0, 0)));
    }

    #[test]
    fn code_scrolls_instead_of_wrapping() {
        let fonts = Fonts::load();
        let src = format!("```\n{}\n```", "x".repeat(300));
        let mut d = markdown(&fonts, &src, 400.0, None);
        assert_eq!(d.texts[0].layout.line_count(), 1);
        assert!(matches!(d.decos[0].deco, Deco::Code { content_w, .. } if content_w > 400.0));
        let (x, y) = (d.texts[0].x + 10.0, d.texts[0].y + 2.0);
        let unscrolled = d.hit(x, y).unwrap().1;
        d.code_scroll[0] = 200.0;
        assert!(d.hit(x, y).unwrap().1 > unscrolled + 10, "hits land on the scrolled text");
        // A streamed rebuild keeps the scroll.
        let next = markdown(&fonts, &format!("{src}\n\nmore"), 400.0, Some(d));
        assert!((next.code_scroll[0] - 200.0).abs() < f32::EPSILON);
        // Once it fits its frame it stands at its start.
        let wide = markdown(&fonts, &src, 6_000.0, Some(next));
        assert!(wide.code_scroll[0].abs() < f32::EPSILON);
    }

    /// A drag that marks text in a code block wider than its frame: past the side of what shows it marks to
    /// the letter at that edge (never one scrolled out of sight), and the block scrolls on under it.
    #[test]
    fn a_drag_past_a_code_blocks_side_scrolls_it() {
        let fonts = Fonts::load();
        let src = format!("```\n{}\n```\n\nAfter it.", "x".repeat(300));
        let mut d = markdown(&fonts, &src, 400.0, None);
        let piece = &d.texts[0];
        let (left, y, shown) = (piece.x, piece.y + 2.0, 400.0 - 2.0 * CODE_PAD);
        let most = piece.layout.width() - shown;
        let at_edge = d.hit(left + shown, y).unwrap();
        assert_eq!(d.hit(left + shown + 300.0, y), Some(at_edge), "far past the edge is the edge");
        assert_eq!(d.hit(left - 50.0, y), Some((0, 0)), "before the start is the start");

        // Held still past the right, it goes on frame after frame, faster further out, as far as the end.
        assert!(!d.drag_code(at_edge, left + shown - 1.0, 0.016), "within what shows it stays");
        assert!(d.drag_code(at_edge, left + shown + 20.0, 0.016));
        let near = d.code_scroll[0];
        assert!(d.drag_code(at_edge, left + shown + 80.0, 0.016));
        assert!(d.code_scroll[0] - near > near, "further past, faster");
        assert!(d.hit(left + shown + 80.0, y).unwrap().1 > at_edge.1, "what is marked follows");
        for _ in 0..1_000 {
            d.drag_code(at_edge, left + shown + 80.0, 0.016);
        }
        assert!((d.code_scroll[0] - most).abs() < 0.01, "to its end and no further");
        assert_eq!(d.hit(left + shown + 80.0, y).unwrap().1, 300, "the last letter");
        // Back past the left, back to the start.
        for _ in 0..1_000 {
            d.drag_code(at_edge, left - 80.0, 0.016);
        }
        assert!(d.code_scroll[0].abs() < f32::EPSILON);
        // Text that is no code block has nothing to scroll.
        assert!(!d.drag_code((1, 0), left + 2_000.0, 0.016));
    }

    #[test]
    fn a_mermaid_block_is_drawn_once_it_is_closed() {
        let fonts = Fonts::load();
        let drawn = |d: &Doc| d.decos.iter().filter(|piece| matches!(piece.deco, Deco::Diagram { .. })).count();
        let source = "flowchart LR\n A[Start] --> B{Sure?}\n B -->|yes| C[(Store)]";
        // Still being written: the text it is, in a code block, so nothing jumps about under the words.
        let writing = markdown(&fonts, &format!("Look:\n\n```mermaid\n{source}"), 600.0, None);
        assert_eq!((drawn(&writing), writing.code(0)), (0, Some(source)));
        // Closed: a diagram, whose text is still what Copy gives.
        let closed = format!("Look:\n\n```mermaid\n{source}\n```\n\nAfter.");
        let d = markdown(&fonts, &closed, 600.0, Some(writing));
        assert_eq!((drawn(&d), d.code(0)), (1, Some(source)));
        let Some((frame, picture)) = d.decos.iter().find_map(|piece| match &piece.deco {
            Deco::Diagram { w, h, picture, name, problems, .. } => {
                assert_eq!((*name, problems.len()), ("Flowchart", 0));
                Some(((*w, *h), picture.size))
            }
            _ => None,
        }) else {
            panic!("a diagram")
        };
        assert!(
            picture.0 > 150.0 && picture.0 <= frame.0 && picture.1 + CODE_HEADER < frame.1,
            "{frame:?} {picture:?}"
        );
        assert!(d.texts.iter().any(|piece| piece.text == "After." && piece.y >= frame.1), "what follows is under it");
        // What follows it is written on: the diagram stays where it is.
        let before = d.decos.iter().position(|piece| matches!(piece.deco, Deco::Diagram { .. }));
        let more = markdown(&fonts, &format!("{closed} And more."), 600.0, Some(d));
        assert_eq!(
            (drawn(&more), more.decos.iter().position(|piece| matches!(piece.deco, Deco::Diagram { .. }))),
            (1, before)
        );
        // Narrower than it is: made smaller as far as it stays readable, then it scrolls.
        let wide = "flowchart LR\n a[A long first step] --> b[A long second step] --> c[A long third step] --> d[The last one]";
        let narrow = markdown(&fonts, &format!("```mermaid\n{wide}\n```"), 300.0, None);
        assert!(
            narrow.decos.iter().any(|piece| matches!(piece.deco, Deco::Diagram { w, content_w, .. } if content_w > w))
        );
        // A line that says nothing is left out and said; the rest is drawn.
        let odd = markdown(&fonts, &format!("```mermaid\n{source}\n what is this ]\n```"), 600.0, None);
        assert!(odd.decos.iter().any(
            |piece| matches!(&piece.deco, Deco::Diagram { problems, .. } if problems.len() == 1 && problems[0].0 == 4)
        ));
        // What is no diagram, a kind that is not drawn here, or one with nothing in it: the code it is.
        for other in [
            "```mermaid\nnot a diagram\n```",
            "```mermaid\nsankey-beta\n a,b,1\n```",
            "```mermaid\nflowchart TD\n```",
            "```rust\nflowchart TD\n A --> B\n```",
        ] {
            let d = markdown(&fonts, other, 600.0, None);
            assert_eq!(drawn(&d), 0, "{other}");
            assert!(d.decos.iter().any(|piece| matches!(piece.deco, Deco::Code { .. })), "{other}");
        }
    }

    #[test]
    fn pictures_on_disk_sit_side_by_side() {
        let fonts = Fonts::load();
        let folder = assets_dir();
        let src = "Lineup:\n![big](icon/256.png)\n![small](icon/64.png)\n![gone](icon/none.png)\n\n\
                   - `icon/missing.png` was never made\n\nAfter.";
        let d = Doc::markdown_in(&fonts, src, (600.0, 1.0), INK_TEXT, &folder, None);
        let boxes: Vec<_> = d
            .decos
            .iter()
            .filter_map(|piece| match &piece.deco {
                Deco::Picture { path, w, h } => Some((piece.x, piece.y, *w, *h, path.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(boxes.len(), 2, "the two that are there");
        // At their own sizes, which fit: side by side, the gap between them.
        let ((x0, y0, w0, h0, big), (x1, y1, w1, h1, _)) = (boxes[0], boxes[1]);
        assert!(big.ends_with("256.png") && (y0 - y1).abs() < f32::EPSILON);
        assert_eq!((w0, h0, w1, h1, x1 - x0), (256.0, 256.0, 64.0, 64.0, 256.0 + PICTURE_GAP));
        // One that is not there stands as where it was looked for; a code span's says itself.
        let words: Vec<&str> = d.texts.iter().map(|piece| piece.text.as_str()).collect();
        assert_eq!(words, ["Lineup:", "icon/none.png", "icon/missing.png was never made", "After."]);
        let online = doc("![the chart](https://example.com/c.png)");
        assert_eq!(
            (online.texts[0].text.as_str(), online.texts[0].links.as_slice()),
            ("the chart", &["https://example.com/c.png".to_owned()][..])
        );
        assert!(d.texts[2].y > y0 + h0, "the pictures come under what is not there");

        // In a narrow column the large one shrinks (in steps) and the small one goes under it.
        let narrow = Doc::markdown_in(&fonts, "![](icon/256.png)\n![](icon/64.png)", (230.0, 1.0), 0, &folder, None);
        let shown: Vec<(f32, f32)> = narrow.decos.iter().map(|piece| (piece.y, piece.x)).collect();
        assert_eq!(shown, [(0.0, 0.0), (224.0 + PICTURE_GAP, 0.0)]);
        // A column with less than no room (a window shrunk past its margins) still lays them out.
        let none = Doc::markdown_in(&fonts, "![](icon/256.png)\n![](icon/64.png)", (-8.0, 1.0), 0, &folder, None);
        assert!(none.decos.iter().all(|piece| matches!(piece.deco, Deco::Picture { w, .. } if w >= 1.0)));
        // Without a folder, a relative path finds nothing.
        assert!(doc("![](icon/256.png)").decos.is_empty());
    }

    #[test]
    fn a_row_of_pictures_fills_its_width() {
        // Two wide shots share a row; the small one keeps its size and the other takes the rest.
        let wide = [(1600.0, 900.0), (1600.0, 900.0)];
        let h = row_height(&wide, &[1024.0, 1024.0], 2.0 * 320.0 + PICTURE_GAP);
        assert!((h - 180.0).abs() < 0.01, "{h}");
        let mixed = [(64.0, 64.0), (1600.0, 900.0)];
        let h = row_height(&mixed, &[64.0, 1024.0], 64.0 + PICTURE_GAP + 320.0);
        assert!((h - 180.0).abs() < 0.01, "{h}");
        assert!((row_height(&[(10.0, 10.0)], &[10.0], 800.0) - PICTURE_HEIGHT).abs() < f32::EPSILON);
    }

    #[test]
    fn pictures_are_only_found_on_this_computer() {
        let assets = assets_dir();
        let icon = assets.join("icon").join("256.png");
        let absolute = icon.to_string_lossy().into_owned();
        assert_eq!(on_disk("icon/256.png", &assets).map(PathBuf::from), Some(assets.join("icon/256.png")));
        assert_eq!(on_disk(&absolute, Path::new("")), Some(absolute.clone()));
        let url = format!("file://{}{}", if absolute.starts_with('/') { "" } else { "/" }, absolute.replace('\\', "/"));
        assert!(on_disk(&url.replace(' ', "%20"), Path::new("")).is_some(), "{url}");
        for elsewhere in [
            r"\\host\share\a.png",
            "//host/share/a.png",
            r"\\?\UNC\host\a.png",
            r"\/host/a.png",
            "file://host/share/a.png",
            "https://example.com/a.png",
            "icon/256.png",
        ] {
            assert_eq!(on_disk(elsewhere, Path::new("")), None, "{elsewhere}");
        }
        // One that is there, written as a path on the network is: not looked for, however it is spelled.
        let there = if cfg!(windows) { format!(r"\\?\{absolute}") } else { format!("/{absolute}") };
        assert!(Path::new(&there).exists(), "{there}");
        let encoded = there.replace('\\', "%5C").replace('/', "%2F");
        for spelled in [there.clone(), encoded.clone(), format!("~/{there}"), format!("~/{encoded}")] {
            assert_eq!(on_disk(&spelled, Path::new("")), None, "{spelled}");
        }
        // Only pictures: not another file, nor a folder.
        assert_eq!(on_disk("../Cargo.toml", &assets), None);
        assert_eq!(on_disk("icon", &assets), None);
        assert_eq!(decode_percent("a%20b%2"), Some("a b%2".into()));
        assert_eq!(decode_percent("%ff"), None);
    }

    #[test]
    fn links_find_files_in_the_folder() {
        let assets = assets_dir();
        let page = assets.join("Inter-LICENSE.txt");
        for named in [
            "Inter-LICENSE.txt",
            " Inter-LICENSE.txt ",
            "Inter-LICENSE.txt#L3",
            "Inter-LICENSE.txt:3",
            "Inter-LICENSE.txt:3:7",
            "Inter-LICENSE.txt?raw",
            "./Inter-LICENSE.txt",
            "Inter%2DLICENSE.txt",
        ] {
            assert_eq!(local_file(named, &assets), Some(page.clone()), "{named}");
        }
        let full = page.to_string_lossy().into_owned();
        assert_eq!(local_file(&full, Path::new("")), Some(page.clone()), "in full, without a folder");
        if cfg!(unix) {
            assert_eq!(local_file(&format!("file://{full}"), Path::new("")), Some(page.clone()));
            assert_eq!(local_file(&format!("file://localhost{full}:3"), Path::new("")), Some(page.clone()));
        }
        // As Git Bash names it on Windows: `/c/project/plan.md`, with or without a folder to start from.
        if cfg!(target_os = "windows") {
            let (drive, below) = full.split_once(':').expect("a path in full names its drive");
            let bash = format!("/{}{}", drive.to_lowercase(), below.replace('\\', "/"));
            for folder in [assets.as_path(), Path::new("")] {
                assert_eq!(local_file(&bash, folder), Some(page.clone()), "{bash}");
                assert_eq!(local_file(&format!("{bash}:12"), folder), Some(page.clone()), "{bash}:12");
            }
        }
        assert_eq!(on_drive("/c/project/plan.md").is_some(), cfg!(target_os = "windows"));
        for other in ["/cc/plan.md", "c/plan.md", "/1/plan.md", "plan.md", "", "/", "/c", "/c/"] {
            assert_eq!(on_drive(other), None, "{other}");
        }
        // A switch of a command is no drive: `cmd /c dir` links nothing.
        assert_eq!((local_file("/c", Path::new("")), local_file("/c/", Path::new(""))), (None, None));
        // A folder is a target too.
        assert_eq!(local_file("icon", &assets), Some(assets.join("icon")));
        for nothing in [
            "",
            "#heading",
            "missing.html",
            "https://example.com/Inter-LICENSE.txt",
            "mailto:someone@example.com",
            "file://host/share/Inter-LICENSE.txt",
            "//host/share/Inter-LICENSE.txt",
            r"\\host\share\Inter-LICENSE.txt",
        ] {
            assert_eq!(local_file(nothing, &assets), None, "{nothing}");
        }
        // Without a folder, a relative path names nothing.
        assert_eq!(local_file("Inter-LICENSE.txt", Path::new("")), None);
        assert_eq!(without_line("C:"), "C:");
        assert_eq!(without_line(r"C:\a\main.rs:12:5"), r"C:\a\main.rs");
        assert_eq!(without_line("a:b:12"), "a:b");
    }

    #[test]
    fn code_spans_that_name_files() {
        for file in
            ["theme-options.html", "src/main.rs:12", "crates/desktop", r"a\b", ".env", "My Docs/a.txt", "x.md#top"]
        {
            assert!(names_file(file), "{file}");
        }
        for code in [
            "0.1.17",
            "1.5",
            "Option::None",
            "foo()",
            "a = b",
            "--release",
            "plain",
            "https://a.io/x.html",
            "two words.md",
            "/",
        ] {
            assert!(!names_file(code), "{code}");
        }
        let fonts = Fonts::load();
        let assets = assets_dir();
        let src = "See `Inter-LICENSE.txt`, `missing.txt` and `x.len()`.\n\n| file |\n|---|\n| `icon/64.png` |";
        let d = Doc::markdown_in(&fonts, src, (600.0, 1.0), INK_TEXT, &assets, None);
        // Only the one that is there is a link, to the whole path.
        assert_eq!(d.texts[0].links, [assets.join("Inter-LICENSE.txt").to_string_lossy()]);
        assert!(d.texts.iter().any(|t| t.links == [assets.join("icon/64.png").to_string_lossy()]), "in a table too");
        // Without a folder, a name finds nothing.
        assert!(markdown(&fonts, src, 600.0, None).texts.iter().all(|t| t.links.is_empty()));
    }

    #[test]
    fn names_written_out_are_links() {
        let assets = assets_dir();
        let page = assets.join("Inter-LICENSE.txt");
        let full = page.to_string_lossy().into_owned();
        // What `text` makes a link, and to what; it is the running text of a block as it is.
        let linked = |text: &str, folder: &Path| -> Vec<(String, String)> {
            let plain = Inline { text: text.to_owned(), ..Inline::default() };
            let Some(inline) = with_files(&plain, folder) else { return Vec::new() };
            assert_eq!(inline.text, text, "the words stay as they were");
            let links = inline.spans.iter().filter(|(_, mark)| mark.link != 0);
            links
                .map(|(range, mark)| {
                    (inline.text[range.clone()].to_owned(), inline.links[usize::from(mark.link) - 1].clone())
                })
                .collect()
        };
        // In full and by its name from the folder, without the sentence's punctuation, with a line.
        let said = format!("Open {full} to read it (or see Inter-LICENSE.txt:3). The icons are in \"icon/\".");
        let icons = assets.join("icon/").to_string_lossy().into_owned();
        assert_eq!(
            linked(&said, &assets),
            [
                (full.clone(), full.clone()),
                ("Inter-LICENSE.txt:3".to_owned(), full.clone()),
                ("icon/".to_owned(), icons)
            ]
        );
        // In full it needs no folder; by its name it does.
        assert_eq!(linked(&said, Path::new("")), [(full.clone(), full.clone())]);
        // What is not there is no link, nor what only looks like a name; none of these is.
        let none =
            "See missing.txt, e.g. this and/or that, v0.3.0, 1.5 times, example.com/page, a.b.c() and /icon or \\icon.";
        assert!(linked(none, &assets).is_empty());
        // A folder's name may have blanks: a path from its root runs on over them to what is there.
        let folder = std::env::temp_dir().join(format!("atroxabot names {}", std::process::id()));
        let plan = folder.join("My Files").join("the plan.md");
        fs::create_dir_all(folder.join("My Files")).expect("a folder to make");
        fs::write(&plan, "plan").expect("a file to write");
        let (plan, folder) = (plan.to_string_lossy().into_owned(), folder.to_string_lossy().into_owned());
        let found = linked(&format!("It is in {plan} now, and ({folder}) is its folder."), Path::new(""));
        let gone = linked(&format!("Not {plan}.gone and more words after it"), Path::new(""));
        fs::remove_dir_all(&folder).expect("the folder to remove");
        assert_eq!(found, [(plan.clone(), plan), (folder.clone(), folder)]);
        assert!(gone.is_empty());

        // What a path from its root starts with.
        for root in [r"C:\a", "C:/a", "~/a", r"~\a", "/usr/bin", "/c/project"] {
            assert!(from_root(root), "{root}");
        }
        for other in
            ["/users", "/c", "/c/", "//host/share", r"\\host\share", r"\Windows", "C:", "C:a", "docs/a.md", "~", ""]
        {
            assert!(!from_root(other), "{other}");
        }
        // However much a block says, only so much of it is looked for on disk.
        let (mut looked, mut found) = (0, Vec::new());
        let many = "no/thing ".repeat(10_000);
        written_out(&many, 0..many.len(), &assets, &mut looked, &mut found);
        assert_eq!((looked, found.len()), (NAMES_LOOKED_FOR, 0));
        let roots = r"C:\no\thing and ".repeat(10_000);
        written_out(&roots, 0..roots.len(), &assets, &mut 0, &mut found);
        assert!(found.is_empty());
    }

    #[test]
    fn a_reply_and_a_question_link_what_they_name() {
        let fonts = Fonts::load();
        let assets = assets_dir();
        let page = assets.join("Inter-LICENSE.txt").to_string_lossy().into_owned();
        let picture = assets.join("icon/64.png").to_string_lossy().into_owned();
        // In a reply: written out, in a code span, and in what is emphasised; a link stays the link it is.
        let src = "See Inter-LICENSE.txt, `Inter-LICENSE.txt` and **icon/64.png**, or [the page](https://a.io/Inter-LICENSE.txt).";
        let d = Doc::markdown_in(&fonts, src, (600.0, 1.0), INK_TEXT, &assets, None);
        assert_eq!(
            d.texts[0].links,
            ["https://a.io/Inter-LICENSE.txt", page.as_str(), page.as_str(), picture.as_str()]
        );
        // In a question, whose words are one run with their line breaks kept.
        let asked = "Which licence?\n\n- `Inter-LICENSE.txt` as it is\n- one from https://a.io";
        let d = Doc::inline_in(&fonts, asked, theme::BODY, (600.0, 1.0), &assets);
        assert_eq!(d.texts.len(), 1);
        assert_eq!(d.texts[0].text, "Which licence?\n\n- Inter-LICENSE.txt as it is\n- one from https://a.io");
        assert_eq!(d.texts[0].links, ["https://a.io", page.as_str()]);
        assert!(d.fits(600.0, 1.0) && d.height > 3.0 * d.texts[0].layout.line_height());
        // Plain words are laid out as plain words are.
        let plain = Doc::inline_in(&fonts, "Keep it?", theme::BODY, (600.0, 1.0), &assets);
        let same = TextLayout::new(&fonts, "Keep it?", theme::BODY, Some(600.0), 1.0);
        assert!((plain.height - same.height()).abs() < f32::EPSILON && plain.texts[0].links.is_empty());
    }

    #[test]
    fn columns_fit() {
        assert_eq!(fit_columns(&[50.0, 60.0], 400.0), [50.0, 60.0]);
        let w = fit_columns(&[50.0, 600.0, 900.0], 400.0);
        assert!((w[0] - 50.0).abs() < f32::EPSILON);
        assert!(w.iter().sum::<f32>() <= 401.0);
    }
}
