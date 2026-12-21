//! Text-editing state for input fields, independent of rendering: of how it is drawn only the slide of a
//! one-line field is kept here, so that the text stays where it is from one frame to the next.
//!
//! Positions are byte offsets that always sit on `char` boundaries.
//! ponytail: movement is per `char`, not per grapheme cluster; combined
//! emoji or accents need two presses. Add `unicode-segmentation` if it matters.

use std::ops::Range;

use crate::font::{is_emoji_joiner, is_regional_indicator};
use crate::heard::Heard;

/// An editable string with a caret and an optional selection.
#[derive(Debug, Clone, Default)]
pub struct Editor {
    text: String,
    /// Caret position.
    cursor: usize,
    /// Other end of the selection; equal to `cursor` when nothing is selected.
    anchor: usize,
    /// Maximum number of chars, if limited.
    max_chars: Option<usize>,
    /// Only chars passing this filter are inserted.
    filter: Option<fn(char) -> bool>,
    /// What it held before each change, for undo and redo.
    past: Past,
    /// How far a field that shows it on one line slid it to the left, as last drawn: kept, so that the
    /// text moves only as far as the caret needs and not under a click.
    slide: f32,
    /// What the user says to it right now, which shows at the caret and is not in the text yet.
    pub heard: Option<Heard>,
}

/// How many changes can be taken back.
const STEPS: usize = 200;
/// How much text the changes that can be taken back may hold together, in bytes: a very long
/// draft keeps fewer of them.
const KEPT: usize = 2_000_000;

/// The text with its caret and selection, as it was before a change.
#[derive(Debug, Clone)]
struct Before {
    text: String,
    cursor: usize,
    anchor: usize,
}

/// A change that goes on: the next one of its kind is taken back with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Run {
    /// Letters typed one at a time; `true` while they are blanks.
    Typing(bool),
    /// Letters deleted one at a time.
    Erasing,
}

/// What an editor held before its changes.
#[derive(Debug, Clone, Default)]
struct Past {
    /// Before each change that can be taken back, the latest last.
    undo: Vec<Before>,
    /// Before each change that was taken back, the latest last: what redo returns to.
    redo: Vec<Before>,
    /// The change that goes on, if the latest one does.
    run: Option<Run>,
}

impl Past {
    /// Keeps `before` as a step to go back to, letting go of the oldest beyond what is kept.
    fn keep(&mut self, before: Before) {
        self.undo.push(before);
        let mut held: usize = self.undo.iter().map(|step| step.text.len()).sum();
        let mut gone = 0;
        while self.undo.len() - gone > 1 && (self.undo.len() - gone > STEPS || held > KEPT) {
            held -= self.undo[gone].text.len();
            gone += 1;
        }
        self.undo.drain(..gone);
    }
}

/// What a secret (an API key, an answer nobody should read over a shoulder) shows as instead of `text`:
/// a star per byte, so the caret and the mouse land where they would in the text itself.
#[must_use]
pub fn stars(text: &str) -> String {
    "*".repeat(text.len())
}

impl Editor {
    /// An editor limited to `max_chars` chars that pass `filter`.
    #[must_use]
    pub fn restricted(max_chars: usize, filter: fn(char) -> bool) -> Self {
        Self { max_chars: Some(max_chars), filter: Some(filter), ..Self::default() }
    }

    /// Whether typing `c` would insert it.
    fn accepts(&self, c: char) -> bool {
        self.filter.map_or(c == '\n' || c == '\t' || !c.is_control(), |f| f(c))
    }

    /// Current contents.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Caret byte offset.
    #[must_use]
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Selected byte range (empty when nothing is selected).
    #[must_use]
    pub fn selection(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    /// The selected text.
    #[must_use]
    pub fn selected_text(&self) -> &str {
        &self.text[self.selection()]
    }

    /// Empties the editor and returns what it held. What it held is gone for good (it was sent, or
    /// put away): undo does not bring it back.
    pub fn take(&mut self) -> String {
        self.cursor = 0;
        self.anchor = 0;
        self.past = Past::default();
        std::mem::take(&mut self.text)
    }

    /// Holds `text` from now on, the caret at its end, as if nothing had been written before: what
    /// was there is not a step to go back to.
    pub fn set(&mut self, text: &str) {
        self.take();
        self.insert(text);
        self.past = Past::default();
    }

    /// Takes back the latest change, with the caret and selection as they were before it. Letters
    /// typed or deleted one after another go together, a word at a time.
    pub fn undo(&mut self) {
        if let Some(before) = self.past.undo.pop() {
            let now = self.swap(before);
            self.past.redo.push(now);
        }
        self.past.run = None;
    }

    /// Makes the change that [`Editor::undo`] took back again. Nothing to do once something else
    /// was changed since.
    pub fn redo(&mut self) {
        if let Some(after) = self.past.redo.pop() {
            let now = self.swap(after);
            self.past.undo.push(now);
        }
        self.past.run = None;
    }

    /// Holds what `other` says, and returns what it held.
    fn swap(&mut self, other: Before) -> Before {
        let now = Before {
            text: std::mem::replace(&mut self.text, other.text),
            cursor: std::mem::replace(&mut self.cursor, other.cursor),
            anchor: std::mem::replace(&mut self.anchor, other.anchor),
        };
        // What is put back may be longer than the field takes now, or its caret off a letter: never trusted.
        self.cursor = self.text.floor_char_boundary(self.cursor.min(self.text.len()));
        self.anchor = self.text.floor_char_boundary(self.anchor.min(self.text.len()));
        now
    }

    /// Makes a change with `edit`, and keeps what was there before it as a step to go back to,
    /// unless nothing changed or it goes on with the change before it (`run`).
    fn change(&mut self, run: Option<Run>, edit: impl FnOnce(&mut Self)) {
        let before = Before { text: self.text.clone(), cursor: self.cursor, anchor: self.anchor };
        let joins = match (self.past.run, run) {
            // A blank after letters begins the next word: one step back takes a word.
            (Some(Run::Typing(blank)), Some(Run::Typing(now))) => blank || !now,
            (Some(Run::Erasing), Some(Run::Erasing)) => true,
            _ => false,
        };
        edit(self);
        if self.text == before.text {
            return;
        }
        if !joins {
            self.past.keep(before);
        }
        self.past.redo.clear();
        self.past.run = run;
    }

    /// Replaces the selection with `input`, honouring the filter and limit.
    pub fn insert(&mut self, input: &str) {
        // One letter over nothing selected is typing, which goes on; anything else is a step of its own.
        let mut letters = input.chars();
        let run = match (letters.next(), letters.next()) {
            (Some(letter), None) if self.selection().is_empty() => Some(Run::Typing(letter.is_whitespace())),
            _ => None,
        };
        self.change(run, |editor| editor.put(input));
    }

    /// [`Editor::insert`], as the change it makes.
    fn put(&mut self, input: &str) {
        self.delete_selection();
        let budget = self.max_chars.map_or(usize::MAX, |max| max.saturating_sub(self.text.chars().count()));
        let filtered: String = input
            .replace("\r\n", "\n")
            .chars()
            .map(|c| if c == '\r' { '\n' } else { c })
            .filter(|&c| self.accepts(c))
            .take(budget)
            .collect();
        self.text.insert_str(self.cursor, &filtered);
        self.cursor += filtered.len();
        self.anchor = self.cursor;
    }

    /// Deletes the selection, or the char/word before the caret.
    pub fn backspace(&mut self, word: bool) {
        let run = (!word && self.selection().is_empty()).then_some(Run::Erasing);
        self.change(run, |editor| {
            if editor.selection().is_empty() {
                editor.anchor = if word { editor.word_left(editor.cursor) } else { editor.prev(editor.cursor) };
            }
            editor.delete_selection();
        });
    }

    /// Deletes the selection, or the char/word after the caret.
    pub fn delete(&mut self, word: bool) {
        let run = (!word && self.selection().is_empty()).then_some(Run::Erasing);
        self.change(run, |editor| {
            if editor.selection().is_empty() {
                editor.anchor = if word { editor.word_right(editor.cursor) } else { editor.next(editor.cursor) };
            }
            editor.delete_selection();
        });
    }

    /// Moves left by a char or word; collapses an unextended selection to its start.
    pub fn left(&mut self, word: bool, select: bool) {
        let target = if !select && !self.selection().is_empty() {
            self.selection().start
        } else if word {
            self.word_left(self.cursor)
        } else {
            self.prev(self.cursor)
        };
        self.set_cursor(target, select);
    }

    /// Moves right by a char or word; collapses an unextended selection to its end.
    pub fn right(&mut self, word: bool, select: bool) {
        let target = if !select && !self.selection().is_empty() {
            self.selection().end
        } else if word {
            self.word_right(self.cursor)
        } else {
            self.next(self.cursor)
        };
        self.set_cursor(target, select);
    }

    /// Moves to the start of the current logical line.
    pub fn home(&mut self, select: bool) {
        let start = self.text[..self.cursor].rfind('\n').map_or(0, |i| i + 1);
        self.set_cursor(start, select);
    }

    /// Moves to the end of the current logical line.
    pub fn end(&mut self, select: bool) {
        let end = self.text[self.cursor..].find('\n').map_or(self.text.len(), |i| self.cursor + i);
        self.set_cursor(end, select);
    }

    /// Selects everything.
    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.text.len();
        self.past.run = None;
    }

    /// Places the caret at `byte` (snapped to a char boundary), extending the
    /// selection when `select` is set.
    pub fn set_cursor(&mut self, byte: usize, select: bool) {
        let was = (self.cursor, self.anchor);
        self.cursor = self.text.floor_char_boundary(byte);
        if !select {
            self.anchor = self.cursor;
        }
        // The caret was moved: what is typed next is a change of its own.
        if was != (self.cursor, self.anchor) {
            self.past.run = None;
        }
    }

    /// A copy that holds [`stars`] in the text's place, with the caret and the selection where they are:
    /// what a field that hides its text draws.
    #[must_use]
    pub fn masked(&self) -> Self {
        // Drawn every frame: without what the field held before, which is not shown.
        Self {
            text: stars(&self.text),
            cursor: self.cursor,
            anchor: self.anchor,
            max_chars: self.max_chars,
            filter: self.filter,
            past: Past::default(),
            slide: self.slide,
            // Nobody speaks to a field that hides its text.
            heard: None,
        }
    }

    /// Takes the caret, the selection and the slide of `shown`, the [`Editor::masked`] copy the mouse was let at.
    pub fn follow(&mut self, shown: &Self) {
        self.set_cursor(shown.anchor, false);
        self.set_cursor(shown.cursor, true);
        self.slide = shown.slide;
    }

    /// How far its one line is slid to the left where it is drawn.
    #[must_use]
    pub fn slide(&self) -> f32 {
        self.slide
    }

    /// Slides its one line, `width` wide in a box that shows `shown` of it, as little as shows the caret
    /// at `caret` (and never so far that the box shows nothing past the text's end). Returns the slide.
    pub fn slide_to(&mut self, caret: f32, width: f32, shown: f32) -> f32 {
        let most = (width - shown).max(0.0);
        self.slide = self.slide.min(most).max(caret - shown).min(caret).max(0.0);
        self.slide
    }

    /// Slides its one line `by` more (a drag held past the box's edge), within the same bounds.
    pub fn slide_by(&mut self, by: f32, width: f32, shown: f32) {
        self.slide = (self.slide + by).clamp(0.0, (width - shown).max(0.0));
    }

    fn delete_selection(&mut self) {
        let range = self.selection();
        self.text.replace_range(range.clone(), "");
        self.cursor = range.start;
        self.anchor = range.start;
    }

    /// Selects the word around the caret (or the character, if not in a word).
    pub fn select_word(&mut self) {
        let is_word = |c: char| c.is_alphanumeric() || c == '_' || is_combining(c);
        let at = self.cursor;
        let start = self.text[..at]
            .rfind(|c: char| !is_word(c))
            .map_or(0, |i| i + self.text[i..].chars().next().map_or(1, char::len_utf8));
        let end = self.text[at..].find(|c: char| !is_word(c)).map_or(self.text.len(), |i| at + i);
        let (start, end) = if start == end { (at, self.next(at)) } else { (start, end) };
        self.anchor = start;
        self.cursor = end;
        self.past.run = None;
    }

    /// Start of the character cluster before `i`.
    fn prev(&self, i: usize) -> usize {
        // Clusters are found scanning forward; composer drafts are small.
        let mut boundary = 0;
        let mut at = 0;
        while at < i {
            boundary = at;
            at = cluster_end(&self.text, at);
        }
        boundary
    }

    /// End of the character cluster starting at `i`.
    fn next(&self, i: usize) -> usize {
        cluster_end(&self.text, i)
    }

    /// Start of the word before `i`, skipping whitespace first.
    fn word_left(&self, i: usize) -> usize {
        let head = self.text[..i].trim_end();
        head.rfind(char::is_whitespace).map_or(0, |j| j + head[j..].chars().next().map_or(1, char::len_utf8))
    }

    /// End of the word after `i`, skipping whitespace first.
    fn word_right(&self, i: usize) -> usize {
        let tail = &self.text[i..];
        let skipped = tail.len() - tail.trim_start().len();
        let rest = &tail[skipped..];
        i + skipped + rest.find(char::is_whitespace).unwrap_or(rest.len())
    }
}

/// Combining marks: accents typed as separate code points.
fn is_combining(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

/// End of the user-perceived character starting at `i`: a base character
/// plus combining marks, variation selectors, skin tones and ZWJ-joined
/// emoji; flags are pairs of regional indicators.
///
/// ponytail: a practical subset of Unicode grapheme rules (UAX #29), not all
/// of it; Hangul jamo and Indic clusters move per code point.
fn cluster_end(text: &str, i: usize) -> usize {
    let mut chars = text[i..].char_indices().map(|(j, c)| (i + j, c)).peekable();
    let Some((_, first)) = chars.next() else {
        return i;
    };
    let mut end = i + first.len_utf8();
    let mut prev = first;
    while let Some(&(j, c)) = chars.peek() {
        let joins = is_emoji_joiner(c)
            || is_combining(c)
            || prev == '\u{200D}'
            || (is_regional_indicator(prev) && is_regional_indicator(c) && j == i + first.len_utf8());
        if !joins {
            break;
        }
        end = j + c.len_utf8();
        prev = c;
        chars.next();
    }
    end
}

#[cfg(test)]
mod tests {
    use super::{Editor, KEPT, STEPS};

    #[test]
    fn moves_over_whole_clusters() {
        let mut e = Editor::default();
        let family = "👨\u{200D}👩\u{200D}👧";
        e.insert(&format!("a{family}e\u{301}🇳🇱👍🏽"));
        e.home(false);
        e.right(false, false);
        e.right(false, false);
        assert_eq!(e.cursor(), 1 + family.len(), "the family is one step");
        e.right(false, false);
        assert_eq!(&e.text()[..e.cursor()], format!("a{family}e\u{301}"));
        e.end(false);
        e.backspace(false);
        e.backspace(false);
        assert_eq!(e.text(), format!("a{family}e\u{301}"), "skin-toned thumb and flag delete whole");
        e.left(false, false);
        e.select_word();
        assert_eq!(e.selected_text(), "e\u{301}");
    }

    /// Types `text` a letter at a time, as keys do.
    fn typed(editor: &mut Editor, text: &str) {
        for letter in text.chars() {
            editor.insert(letter.encode_utf8(&mut [0; 4]));
        }
    }

    #[test]
    fn undo_takes_back_a_word_at_a_time_and_redo_makes_it_again() {
        let mut e = Editor::default();
        e.undo();
        e.redo();
        assert_eq!(e.text(), "", "nothing to take back yet");
        typed(&mut e, "fix the  parser");
        e.undo();
        assert_eq!((e.text(), e.cursor()), ("fix the", 7), "the blanks go with the word after them");
        e.undo();
        assert_eq!(e.text(), "fix");
        e.undo();
        e.undo();
        assert_eq!(e.text(), "");
        e.redo();
        e.redo();
        assert_eq!((e.text(), e.cursor()), ("fix the", 7));
        // A change made after going back forgets what lay ahead.
        typed(&mut e, "m");
        e.redo();
        assert_eq!(e.text(), "fix them");
        e.undo();
        assert_eq!(e.text(), "fix the");
    }

    #[test]
    fn every_kind_of_change_is_a_step_with_its_selection() {
        let mut e = Editor::default();
        e.insert("one two three");
        // Letters deleted one after another go together; a word deleted is a step of its own.
        e.backspace(false);
        e.backspace(false);
        e.backspace(true);
        assert_eq!(e.text(), "one two ");
        e.undo();
        assert_eq!(e.text(), "one two thr");
        e.undo();
        assert_eq!((e.text(), e.cursor()), ("one two three", 13));
        // Typing over a selection: what was selected comes back selected.
        e.set_cursor(4, false);
        e.set_cursor(7, true);
        typed(&mut e, "2");
        typed(&mut e, "0");
        assert_eq!(e.text(), "one 20 three");
        e.undo();
        assert_eq!(e.text(), "one 2 three", "the letter typed over it, then those after it");
        e.undo();
        assert_eq!((e.text(), e.selected_text()), ("one two three", "two"));
        // Moving the caret ends a run of typing: what is typed elsewhere is taken back alone.
        e.set_cursor(0, false);
        typed(&mut e, "a");
        e.end(false);
        typed(&mut e, "b");
        e.undo();
        assert_eq!(e.text(), "aone two three");
        // A paste is one step, and so is deleting forwards.
        e.insert(" pasted text");
        e.set_cursor(0, false);
        e.delete(false);
        e.undo();
        e.undo();
        assert_eq!(e.text(), "aone two three");
        e.redo();
        assert_eq!(e.text(), "aone two three pasted text");
        // A key that changes nothing is no step.
        e.end(false);
        e.delete(false);
        e.undo();
        assert_eq!(e.text(), "aone two three");
    }

    #[test]
    fn what_was_sent_or_put_back_is_not_a_step() {
        let mut e = Editor::default();
        typed(&mut e, "send this");
        assert_eq!(e.take(), "send this");
        e.undo();
        assert_eq!(e.text(), "", "a sent message does not come back");
        e.set("put back");
        e.undo();
        assert_eq!((e.text(), e.cursor()), ("put back", 8), "nor does one that was put back go");
        typed(&mut e, "!");
        e.undo();
        assert_eq!(e.text(), "put back");
        // A field that takes only so much still does after going back and forth.
        let mut digits = Editor::restricted(3, |c| c.is_ascii_digit());
        digits.insert("12");
        digits.insert("345");
        digits.undo();
        digits.redo();
        assert_eq!(digits.text(), "123");
        // The copy a secret field draws has nothing to go back to, and keeps the field's limits.
        let mut shown = digits.masked();
        shown.undo();
        shown.insert("9x");
        assert_eq!(shown.text(), "***");
    }

    #[test]
    fn only_so_much_is_kept_to_go_back_to() {
        let mut e = Editor::default();
        for step in 0..STEPS + 50 {
            e.insert(&format!("{step} more"));
        }
        let whole = e.text().len();
        for _ in 0..STEPS + 50 {
            e.undo();
        }
        assert!(!e.text().is_empty() && e.text().len() < whole, "the oldest steps were let go of");
        assert_eq!(e.past.redo.len(), STEPS);
        // A very long text keeps fewer steps, and always the latest.
        let mut long = Editor::default();
        long.insert(&"x".repeat(KEPT / 2));
        for _ in 0..5 {
            long.insert("pasted");
        }
        assert!(long.past.undo.len() <= 2, "{}", long.past.undo.len());
        long.undo();
        assert_eq!(long.text().len(), KEPT / 2 + 24);
    }

    #[test]
    fn typing_and_deleting() {
        let mut e = Editor::default();
        e.insert("héllo world");
        e.backspace(false);
        assert_eq!(e.text(), "héllo worl");
        e.backspace(true);
        assert_eq!(e.text(), "héllo ");
        e.left(false, false);
        e.left(false, false);
        e.delete(false);
        assert_eq!(e.text(), "héll ");
        e.home(false);
        e.delete(true);
        assert_eq!(e.text(), " ");
    }

    #[test]
    fn selection_replace_and_navigation() {
        let mut e = Editor::default();
        e.insert("one two\nthree");
        e.home(false);
        e.end(true);
        assert_eq!(e.selected_text(), "three");
        e.insert("3");
        assert_eq!(e.text(), "one two\n3");
        e.select_all();
        e.left(false, false);
        assert_eq!(e.cursor(), 0);
        e.right(true, true);
        assert_eq!(e.selected_text(), "one");
        assert_eq!(e.take(), "one two\n3");
        assert_eq!(e.cursor(), 0);
    }

    #[test]
    fn a_secret_shows_as_stars_with_the_caret_where_it_is() {
        let mut e = Editor::default();
        e.insert("pä55 word");
        e.left(true, true);
        let mut shown = e.masked();
        assert_eq!(shown.text(), "**********", "a star per byte, and nothing of the text");
        assert_eq!((shown.cursor(), shown.selection()), (e.cursor(), e.selection()));
        // Where the mouse put the caret among the stars is where it goes in the text, never inside a character.
        shown.set_cursor(2, false);
        shown.set_cursor(7, true);
        e.follow(&shown);
        assert_eq!((e.selected_text(), e.cursor()), ("ä55 w", 7));
        assert_eq!(e.text(), "pä55 word", "the text itself is as typed");
    }

    /// A one-line field slides its text only as far as the caret needs: a click inside what shows moves
    /// nothing, the caret past either side brings just that much into view, and shorter text slides back.
    #[test]
    fn a_long_line_slides_no_further_than_the_caret_needs() {
        let mut editor = Editor::default();
        // A line 500 wide in a box that shows 100 of it, the caret at its end.
        assert!((editor.slide_to(500.0, 500.0, 100.0) - 400.0).abs() < f32::EPSILON);
        // A click in what shows: the text stays put under the mouse.
        assert!((editor.slide_to(450.0, 500.0, 100.0) - 400.0).abs() < f32::EPSILON);
        assert!((editor.slide_to(401.0, 500.0, 100.0) - 400.0).abs() < f32::EPSILON);
        // Home, or the caret just past the left: only that far.
        assert!((editor.slide_to(380.0, 500.0, 100.0) - 380.0).abs() < f32::EPSILON);
        assert!(editor.slide_to(0.0, 500.0, 100.0).abs() < f32::EPSILON);
        // A drag held past the right slides on, as far as the end and no further.
        editor.slide_by(150.0, 500.0, 100.0);
        assert!((editor.slide() - 150.0).abs() < f32::EPSILON);
        editor.slide_by(10_000.0, 500.0, 100.0);
        assert!((editor.slide() - 400.0).abs() < f32::EPSILON);
        // Most of it deleted: no blank box past the text's end.
        assert!((editor.slide_to(120.0, 120.0, 100.0) - 20.0).abs() < f32::EPSILON);
        assert!(editor.slide_to(40.0, 60.0, 100.0).abs() < f32::EPSILON, "short text does not slide");
        // A field that hides its text slides its stars the same way.
        editor.slide_to(500.0, 500.0, 100.0);
        let mut shown = editor.masked();
        shown.slide_by(-50.0, 500.0, 100.0);
        editor.follow(&shown);
        assert!((editor.slide() - 350.0).abs() < f32::EPSILON);
    }

    #[test]
    fn restricted_input() {
        let mut e = Editor::restricted(6, |c| c.is_ascii_digit());
        e.insert("12a3-45 678");
        assert_eq!(e.text(), "123456");
        e.insert("9");
        assert_eq!(e.text(), "123456");
    }

    #[test]
    fn line_endings_and_control_chars() {
        let mut e = Editor::default();
        e.insert("a\r\n\r\nb\u{1}\tc\rd");
        assert_eq!(e.text(), "a\n\nb\tc\nd");
    }
}
