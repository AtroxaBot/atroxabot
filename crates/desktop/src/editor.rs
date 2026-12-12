//! Text-editing state for input fields, independent of rendering.
//!
//! Positions are byte offsets that always sit on `char` boundaries.
//! ponytail: movement is per `char`, not per grapheme cluster; combined
//! emoji or accents need two presses. Add `unicode-segmentation` if it matters.

use std::ops::Range;

use crate::font::{is_emoji_joiner, is_regional_indicator};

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

    /// Empties the editor and returns what it held.
    pub fn take(&mut self) -> String {
        self.cursor = 0;
        self.anchor = 0;
        std::mem::take(&mut self.text)
    }

    /// Replaces the selection with `input`, honouring the filter and limit.
    pub fn insert(&mut self, input: &str) {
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
        if self.selection().is_empty() {
            self.anchor = if word { self.word_left(self.cursor) } else { self.prev(self.cursor) };
        }
        self.delete_selection();
    }

    /// Deletes the selection, or the char/word after the caret.
    pub fn delete(&mut self, word: bool) {
        if self.selection().is_empty() {
            self.anchor = if word { self.word_right(self.cursor) } else { self.next(self.cursor) };
        }
        self.delete_selection();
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
    }

    /// Places the caret at `byte` (snapped to a char boundary), extending the
    /// selection when `select` is set.
    pub fn set_cursor(&mut self, byte: usize, select: bool) {
        self.cursor = self.text.floor_char_boundary(byte);
        if !select {
            self.anchor = self.cursor;
        }
    }

    /// A copy that holds [`stars`] in the text's place, with the caret and the selection where they are:
    /// what a field that hides its text draws.
    #[must_use]
    pub fn masked(&self) -> Self {
        Self { text: stars(&self.text), ..self.clone() }
    }

    /// Takes the caret and the selection of `shown`, the [`Editor::masked`] copy the mouse was let at.
    pub fn follow(&mut self, shown: &Self) {
        self.set_cursor(shown.anchor, false);
        self.set_cursor(shown.cursor, true);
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
    use super::Editor;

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
