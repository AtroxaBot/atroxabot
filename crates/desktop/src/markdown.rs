//! Markdown for model replies: CommonMark block structure (headings,
//! paragraphs, fenced code, block quotes, nested lists, rules) plus GFM
//! tables, task lists and strike-through.
//!
//! It is built for streaming: anything unterminated (an open code fence, a
//! half-received table) renders as it would once complete, and unmatched
//! emphasis markers stay literal instead of swallowing the rest.
//!
//! Deliberate differences from CommonMark: single newlines inside a paragraph
//! are kept as line breaks (models use them for poems and addresses), raw
//! HTML, setext headings and indented code blocks are treated as text, and a
//! Windows path written out with its drive (`C:\Users\me\.config\_notes`)
//! stands as it was written: its backslashes are the path's, not escapes.
//!
//! A paragraph's pictures (`![what](path)`, and code spans that name an image
//! file) are taken out of its text and follow it as a block of their own
//! ([`Block::Pictures`]), as a reply shows them under what it says.

use std::collections::HashSet;
use std::ops::Range;

/// Inline styling of a text span.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mark {
    /// `**bold**`.
    pub strong: bool,
    /// `*italic*`.
    pub emphasis: bool,
    /// `` `code` ``.
    pub code: bool,
    /// `~~struck~~`.
    pub strike: bool,
    /// Index into [`Inline::links`] plus one; zero when not a link.
    pub link: u16,
}

/// Paragraph-level text with its styled spans.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inline {
    /// The visible text, markers removed.
    pub text: String,
    /// Sorted, non-overlapping styled ranges of `text`.
    pub spans: Vec<(Range<usize>, Mark)>,
    /// Link targets referenced by [`Mark::link`].
    pub links: Vec<String>,
}

/// Column alignment of a table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    /// Default / left.
    #[default]
    Left,
    /// `:-:`.
    Center,
    /// `-:`.
    Right,
}

/// A picture a paragraph shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    /// What it shows, from `![what]`; empty for a code span.
    pub alt: String,
    /// Where it is, as written: a path, or a URL.
    pub src: String,
    /// Only named in a code span, which stays in the text: shown when it
    /// is a picture on disk, and otherwise left to that text.
    pub named: bool,
}

/// One list item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// `[ ]` / `[x]` task state, if a task item.
    pub task: Option<bool>,
    /// Item contents.
    pub blocks: Vec<Block>,
}

/// A block-level element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    /// Running text.
    Paragraph(Inline),
    /// `#` to `######`.
    Heading {
        /// 1 to 6.
        level: u8,
        /// Heading text.
        text: Inline,
    },
    /// A fenced code block.
    Code {
        /// First word of the info string, lower-cased.
        lang: String,
        /// The code, without the fences.
        code: String,
        /// Its closing fence was read: while a reply is still being written, it has not.
        closed: bool,
    },
    /// `>` quotation.
    Quote(Vec<Block>),
    /// Bulleted (`start` is `None`) or numbered list.
    List {
        /// Number of the first item for ordered lists.
        start: Option<u64>,
        /// The items.
        items: Vec<Item>,
    },
    /// `---`.
    Rule,
    /// GFM table.
    Table {
        /// Per-column alignment.
        align: Vec<Align>,
        /// Header cells.
        header: Vec<Inline>,
        /// Body rows, padded to the header's width.
        rows: Vec<Vec<Inline>>,
    },
    /// The pictures of the paragraph before it (or of one that was only
    /// pictures), each once.
    Pictures(Vec<Picture>),
}

/// A document and what it was read as. One that has grown at its end is read again only where that can
/// change what stands there: a long reply is not read from its first word for every few that arrive.
#[derive(Default)]
pub struct Document {
    src: String,
    pub blocks: Vec<Block>,
    /// The byte the first line of each block starts at. A paragraph's pictures start where it does.
    starts: Vec<usize>,
}

impl Document {
    /// Reads `src`. Returns how many of the first blocks are as they were.
    pub fn read(&mut self, src: &str) -> usize {
        // Lines are read one after the other. The first line of the last block may only be half there, and
        // what it turns out to be may still make it part of the block before; no further back.
        let grown = src.starts_with(&self.src);
        let last = self.starts.last().copied().filter(|_| grown).unwrap_or_default();
        let from = self.starts.iter().rev().find(|start| **start < last).copied().unwrap_or_default();
        let kept = self.starts.partition_point(|start| *start < from);
        if !grown {
            self.src.clear();
        }
        self.src.push_str(&src[self.src.len()..]);
        self.starts.truncate(kept);
        let mut before = self.blocks.split_off(kept).into_iter();
        let mut same = kept;
        let rest = &src[from..];
        let lines: Vec<&str> = rest.lines().collect();
        read_lines(&lines, 0, &mut |line, block| {
            if same == self.blocks.len() && before.next().as_ref() == Some(&block) {
                same += 1;
            }
            self.blocks.push(block);
            self.starts.push(from + (lines[line].as_ptr() as usize - rest.as_ptr() as usize));
        });
        same
    }
}

/// Parses a document.
#[cfg(test)]
pub fn parse(src: &str) -> Vec<Block> {
    let mut document = Document::default();
    document.read(src);
    document.blocks
}

fn indent_of(line: &str) -> usize {
    line.chars().take_while(|c| *c == ' ' || *c == '\t').map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

/// Removes up to `n` columns of leading indentation.
fn dedent(line: &str, n: usize) -> &str {
    let mut cols = 0;
    for (i, c) in line.char_indices() {
        if cols >= n || (c != ' ' && c != '\t') {
            return &line[i..];
        }
        cols += if c == '\t' { 4 } else { 1 };
    }
    ""
}

/// An opening code fence: its character, length and info string.
fn fence(trimmed: &str) -> Option<(char, usize, &str)> {
    let c = trimmed.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let len = trimmed.chars().take_while(|x| *x == c).count();
    let info = trimmed[len..].trim();
    (len >= 3 && !(c == '`' && info.contains('`'))).then_some((c, len, info))
}

fn heading(trimmed: &str) -> Option<(u8, &str)> {
    let level = trimmed.bytes().take_while(|b| *b == b'#').count();
    let rest = &trimmed[level..];
    if !(1..=6).contains(&level) || !(rest.is_empty() || rest.starts_with([' ', '\t'])) {
        return None;
    }
    // A closing run of #s is decoration.
    let text = rest.trim();
    let text = text.trim_end_matches('#');
    let text = if text.is_empty() || text.ends_with(' ') { text.trim_end() } else { rest.trim() };
    Some((level as u8, text))
}

fn is_rule(trimmed: &str) -> bool {
    let mut chars = trimmed.chars().filter(|c| !c.is_whitespace());
    let Some(first) = chars.next().filter(|c| matches!(c, '-' | '*' | '_')) else {
        return false;
    };
    let rest: Vec<char> = chars.collect();
    rest.len() >= 2 && rest.iter().all(|c| *c == first)
}

/// The item text after a list marker.
fn after_marker(line: &str) -> &str {
    let trimmed = line.trim_start();
    let marker = trimmed.find([' ', '\t']).unwrap_or(trimmed.len());
    trimmed[marker..].strip_prefix([' ', '\t']).unwrap_or(&trimmed[marker..])
}

/// A list marker: `(content column, ordered start)`.
fn list_marker(line: &str) -> Option<(usize, Option<u64>)> {
    let indent = indent_of(line);
    let trimmed = line.trim_start();
    let (width, start) = if let Some(rest) = trimmed.strip_prefix(['-', '*', '+']) {
        if !(rest.is_empty() || rest.starts_with([' ', '\t'])) {
            return None;
        }
        (1, None)
    } else {
        let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
        let rest = trimmed.get(digits..)?;
        if !(1..=9).contains(&digits) || !rest.starts_with(['.', ')']) {
            return None;
        }
        let after = &rest[1..];
        if !(after.is_empty() || after.starts_with([' ', '\t'])) {
            return None;
        }
        (digits + 1, trimmed[..digits].parse().ok())
    };
    let spaces = trimmed[width..].chars().take_while(|c| *c == ' ').count().clamp(1, 4);
    Some((indent + width + spaces, start))
}

fn split_row(line: &str) -> Vec<&str> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    let mut cells = Vec::new();
    let (mut start, mut escaped, mut in_code) = (0, false, false);
    for (i, c) in line.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '`' => in_code = !in_code,
            '|' if !in_code => {
                cells.push(line[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    cells.push(line[start..].trim());
    cells
}

fn delimiter_row(line: &str) -> Option<Vec<Align>> {
    if !line.contains('-') {
        return None;
    }
    split_row(line)
        .into_iter()
        .map(|cell| {
            let (left, right) = (cell.starts_with(':'), cell.ends_with(':'));
            let dashes = cell.trim_matches(':');
            (!dashes.is_empty() && dashes.chars().all(|c| c == '-')).then_some(match (left, right) {
                (true, true) => Align::Center,
                (false, true) => Align::Right,
                _ => Align::Left,
            })
        })
        .collect()
}

/// Whether `line` would start a block other than a paragraph.
fn starts_block(line: &str) -> bool {
    let trimmed = line.trim_start();
    fence(trimmed).is_some()
        || heading(trimmed).is_some()
        || trimmed.starts_with('>')
        || is_rule(trimmed)
        || list_marker(line).is_some()
}

/// Deepest quote/list nesting parsed as structure; deeper input stays text so
/// hostile input cannot exhaust the stack.
const MAX_DEPTH: usize = 16;

fn parse_lines(lines: &[&str], depth: usize) -> Vec<Block> {
    let mut blocks = Vec::new();
    read_lines(lines, depth, &mut |_, block| blocks.push(block));
    blocks
}

/// Hands `found` each block of `lines` with the line it starts on.
fn read_lines(lines: &[&str], depth: usize, found: &mut dyn FnMut(usize, Block)) {
    let mut paragraph: Vec<&str> = Vec::new();
    // A paragraph ends right before line `i`.
    let flush = |paragraph: &mut Vec<&str>, i: usize, found: &mut dyn FnMut(usize, Block)| {
        if !paragraph.is_empty() {
            let start = i - paragraph.len();
            let (text, pictures) = parse_paragraph(&paragraph.join("\n"));
            if pictures.is_empty() || !text.text.is_empty() {
                found(start, Block::Paragraph(text));
            }
            if !pictures.is_empty() {
                found(start, Block::Pictures(pictures));
            }
            paragraph.clear();
        }
    };
    let mut i = 0;
    while i < lines.len() {
        let (line, start) = (lines[i], i);
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            flush(&mut paragraph, i, found);
            i += 1;
            continue;
        }
        if let Some((c, len, info)) = fence(trimmed) {
            flush(&mut paragraph, i, found);
            let indent = indent_of(line);
            let mut code = Vec::new();
            let mut closed = false;
            i += 1;
            while i < lines.len() {
                let t = lines[i].trim();
                if t.len() >= len && t.chars().all(|x| x == c) {
                    i += 1;
                    closed = true;
                    break;
                }
                code.push(dedent(lines[i], indent));
                i += 1;
            }
            let lang = info.split_whitespace().next().unwrap_or_default().to_ascii_lowercase();
            found(start, Block::Code { lang, code: code.join("\n"), closed });
            continue;
        }
        if let Some((level, text)) = heading(trimmed) {
            flush(&mut paragraph, i, found);
            found(start, Block::Heading { level, text: parse_inline(text) });
            i += 1;
            continue;
        }
        if is_rule(trimmed) {
            flush(&mut paragraph, i, found);
            found(start, Block::Rule);
            i += 1;
            continue;
        }
        if trimmed.starts_with('>') && depth < MAX_DEPTH {
            flush(&mut paragraph, i, found);
            let mut inner = Vec::new();
            while let Some(rest) = lines.get(i).map(|l| l.trim_start()).and_then(|l| l.strip_prefix('>')) {
                inner.push(rest.strip_prefix(' ').unwrap_or(rest));
                i += 1;
            }
            found(start, Block::Quote(parse_lines(&inner, depth + 1)));
            continue;
        }
        if let Some((_, first)) = list_marker(line).filter(|_| depth < MAX_DEPTH) {
            flush(&mut paragraph, i, found);
            let (list, next) = parse_list(lines, i, first.is_some(), depth);
            found(start, Block::List { start: first, items: list });
            i = next;
            continue;
        }
        if paragraph.is_empty()
            && line.contains('|')
            && let Some(align) = lines.get(i + 1).and_then(|l| delimiter_row(l))
            && split_row(line).len() == align.len()
        {
            let header: Vec<Inline> = split_row(line).into_iter().map(parse_inline).collect();
            let mut rows = Vec::new();
            i += 2;
            while let Some(row) = lines.get(i).filter(|l| l.contains('|') && !l.trim().is_empty()) {
                let mut cells: Vec<Inline> = split_row(row).into_iter().map(parse_inline).collect();
                cells.resize(header.len(), Inline::default());
                rows.push(cells);
                i += 1;
            }
            found(start, Block::Table { align, header, rows });
            continue;
        }
        paragraph.push(trimmed);
        i += 1;
    }
    flush(&mut paragraph, i, found);
}

/// Parses list items starting at `lines[i]`; returns them and the index after the list.
fn parse_list(lines: &[&str], mut i: usize, ordered: bool, depth: usize) -> (Vec<Item>, usize) {
    let marker_indent = indent_of(lines[i]);
    let mut items = Vec::new();
    while let Some((content, start)) = lines.get(i).and_then(|l| list_marker(l)) {
        if start.is_some() != ordered || indent_of(lines[i]) != marker_indent {
            break;
        }
        let mut body = vec![after_marker(lines[i])];
        i += 1;
        while let Some(&line) = lines.get(i) {
            let blank = line.trim().is_empty();
            if blank {
                // A blank line continues the item only if indented content follows.
                let next = lines[i + 1..].iter().find(|l| !l.trim().is_empty());
                if next.is_some_and(|l| indent_of(l) >= content) {
                    body.push("");
                    i += 1;
                    continue;
                }
                break;
            }
            if indent_of(line) >= content {
                body.push(dedent(line, content));
            } else if !starts_block(line) && body.last().is_some_and(|l| !l.trim().is_empty()) && !line.contains('|') {
                // Lazy continuation of the item's paragraph.
                body.push(line.trim_start());
            } else {
                break;
            }
            i += 1;
        }
        let mut task = None;
        if let Some(first) = body.first_mut() {
            for (prefix, done) in [("[ ] ", false), ("[x] ", true), ("[X] ", true)] {
                if let Some(rest) = first.strip_prefix(prefix) {
                    task = Some(done);
                    *first = rest;
                }
            }
        }
        items.push(Item { task, blocks: parse_lines(&body, depth + 1) });
    }
    (items, i)
}

/// Parses inline markup.
#[must_use]
pub fn parse_inline(src: &str) -> Inline {
    let mut out = Inline::default();
    inline_into(src, Mark::default(), &mut out, 0, None);
    out
}

/// Parses a paragraph's inline markup, its pictures taken out of the text
/// (which is trimmed of the space they leave) and listed apart, each once.
fn parse_paragraph(src: &str) -> (Inline, Vec<Picture>) {
    let mut out = Inline::default();
    let mut pictures = Vec::new();
    inline_into(src, Mark::default(), &mut out, 0, Some(&mut pictures));
    if !pictures.is_empty() {
        trim(&mut out);
        let mut seen = HashSet::new();
        pictures.retain(|picture| seen.insert(picture.src.clone()));
    }
    (out, pictures)
}

/// Removes the space at the start and end of `inline`'s text, keeping its
/// spans on their characters.
fn trim(inline: &mut Inline) {
    let end = inline.text.trim_end().len();
    let start = end - inline.text[..end].trim_start().len();
    inline.text.truncate(end);
    inline.text.drain(..start);
    inline.spans.retain_mut(|(range, _)| {
        *range = range.start.clamp(start, end) - start..range.end.clamp(start, end) - start;
        range.start < range.end
    });
}

/// Whether a code span's text is the path of a picture: one line ending in
/// the extension of a format the app shows.
fn names_picture(code: &str) -> bool {
    const EXTENSIONS: [&str; 4] = [".png", ".jpg", ".jpeg", ".webp"];
    let lower = code.trim().to_ascii_lowercase();
    lower.len() > 4 && lower.len() <= 1024 && !lower.contains('\n') && EXTENSIONS.iter().any(|e| lower.ends_with(e))
}

fn push_text(out: &mut Inline, text: &str, mark: Mark) {
    if text.is_empty() {
        return;
    }
    let start = out.text.len();
    out.text.push_str(text);
    let end = out.text.len();
    if mark == Mark::default() {
        return;
    }
    match out.spans.last_mut() {
        Some((range, last)) if *last == mark && range.end == start => range.end = end,
        _ => out.spans.push((start..end, mark)),
    }
}

/// Finds the closing run of exactly `n` `c`s after `from`, not preceded by
/// whitespace and not inside a code span.
fn closing_run(src: &str, from: usize, c: u8, n: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'`' => {
                let run = bytes[i..].iter().take_while(|b| **b == b'`').count();
                i += run;
                // Skip to the matching backtick run, if any.
                if let Some(end) = find_backticks(src, i, run) {
                    i = end + run;
                }
            }
            b if b == c => {
                let run = bytes[i..].iter().take_while(|b| **b == c).count();
                let after_space = i > 0 && bytes[i - 1].is_ascii_whitespace();
                let intraword = c == b'_' && bytes.get(i + run).is_some_and(u8::is_ascii_alphanumeric);
                // A `***` run closes an outer marker and an inner one at once
                // (`**bold *inner***`); match the outer from its end.
                if (run == n || run == 3) && !after_space && i > from && !intraword {
                    return Some(i + run - n);
                }
                i += run;
            }
            _ => i += 1,
        }
    }
    None
}

fn find_backticks(src: &str, from: usize, n: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let run = bytes[i..].iter().take_while(|b| **b == b'`').count();
            if run == n {
                return Some(i);
            }
            i += run;
        } else {
            i += 1;
        }
    }
    None
}

/// Length of a bare URL starting at `i`, trailing punctuation excluded.
fn bare_url(src: &str, i: usize) -> Option<usize> {
    let rest = &src[i..];
    if !(rest.starts_with("https://") || rest.starts_with("http://")) {
        return None;
    }
    if i > 0 && src.as_bytes()[i - 1].is_ascii_alphanumeric() {
        return None;
    }
    let mut len = rest.find(|c: char| c.is_whitespace() || c == '<' || c == '>' || c == '"').unwrap_or(rest.len());
    while len > 0 && rest[..len].ends_with(['.', ',', ':', ';', '!', '?', '\'']) {
        len -= 1;
    }
    // Keep a closing parenthesis only when the URL opened one.
    if rest[..len].ends_with(')') && rest[..len].matches('(').count() < rest[..len].matches(')').count() {
        len -= 1;
    }
    (len > "https://".len()).then_some(len)
}

/// Length of a Windows path that starts at `i` with its drive (`C:\Users\me\.config`), up to
/// the next blank or a character no path holds. A model writes such a path out as it is, so
/// its backslashes are no escapes (`\.` and `\_` would lose theirs) and its `_` and `*` no
/// emphasis.
fn drive_path(src: &str, i: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let rooted = bytes.get(i).is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(i + 1) == Some(&b':')
        && bytes.get(i + 2) == Some(&b'\\');
    // `abc:\x` is no drive.
    if !rooted || (i > 0 && bytes[i - 1].is_ascii_alphanumeric()) {
        return None;
    }
    let rest = &src[i..];
    Some(rest.find(|c: char| c.is_whitespace() || matches!(c, '`' | '<' | '>' | '"' | '|')).unwrap_or(rest.len()))
}

fn with_link(out: &mut Inline, mark: Mark, url: &str) -> Mark {
    out.links.push(url.to_owned());
    Mark { link: u16::try_from(out.links.len()).unwrap_or(u16::MAX), ..mark }
}

/// Parses `src` into `out` in `mark`. With `pictures`, a paragraph's: its
/// pictures go there instead of into the text.
fn inline_into(src: &str, mark: Mark, out: &mut Inline, depth: usize, mut pictures: Option<&mut Vec<Picture>>) {
    if depth >= MAX_DEPTH {
        push_text(out, src, mark);
        return;
    }
    let bytes = src.as_bytes();
    let mut i = 0;
    let mut plain = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(len) = drive_path(src, i) {
            // It stays in the text as written; only a backslash written twice (as Markdown
            // asks for one) is one.
            let end = i + len;
            while i < end {
                if bytes[i] == b'\\' && i + 1 < end && bytes[i + 1] == b'\\' {
                    push_text(out, &src[plain..=i], mark);
                    plain = i + 2;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        let consumed = match b {
            b'\\' if bytes.get(i + 1).is_some_and(u8::is_ascii_punctuation) => {
                push_text(out, &src[plain..i], mark);
                push_text(out, &src[i + 1..i + 2], mark);
                Some(i + 2)
            }
            b'`' => {
                let run = bytes[i..].iter().take_while(|x| **x == b'`').count();
                find_backticks(src, i + run, run).map(|end| {
                    push_text(out, &src[plain..i], mark);
                    let code = &src[i + run..end];
                    let code = if code.len() > 2 && code.starts_with(' ') && code.ends_with(' ') {
                        &code[1..code.len() - 1]
                    } else {
                        code
                    };
                    push_text(out, code, Mark { code: true, ..mark });
                    if let Some(list) = pictures.as_deref_mut().filter(|_| names_picture(code)) {
                        list.push(Picture { alt: String::new(), src: code.trim().to_owned(), named: true });
                    }
                    end + run
                })
            }
            b'*' | b'_' => {
                let run = bytes[i..].iter().take_while(|x| **x == b).count().min(3);
                let opens = bytes.get(i + run).is_some_and(|n| !n.is_ascii_whitespace());
                let intraword = b == b'_' && i > 0 && bytes[i - 1].is_ascii_alphanumeric();
                (opens && !intraword).then(|| closing_run(src, i + run, b, run)).flatten().map(|end| {
                    push_text(out, &src[plain..i], mark);
                    let inner = Mark { strong: mark.strong || run >= 2, emphasis: mark.emphasis || run != 2, ..mark };
                    inline_into(&src[i + run..end], inner, out, depth + 1, pictures.as_deref_mut());
                    end + run
                })
            }
            b'~' if bytes.get(i + 1) == Some(&b'~') => closing_run(src, i + 2, b'~', 2).map(|end| {
                push_text(out, &src[plain..i], mark);
                inline_into(&src[i + 2..end], Mark { strike: true, ..mark }, out, depth + 1, pictures.as_deref_mut());
                end + 2
            }),
            b'!' if pictures.is_some() && bytes.get(i + 1) == Some(&b'[') => {
                link_at(src, i + 1).map(|(alt, url, end)| {
                    push_text(out, &src[plain..i], mark);
                    if let Some(list) = pictures.as_deref_mut() {
                        list.push(Picture { alt: alt.trim().to_owned(), src: url.to_owned(), named: false });
                    }
                    // A picture on a line of its own takes its line break along.
                    let alone = i == 0 || bytes[i - 1] == b'\n';
                    if alone && bytes.get(end) == Some(&b'\n') { end + 1 } else { end }
                })
            }
            b'[' => link_at(src, i).map(|(text, url, end)| {
                push_text(out, &src[plain..i], mark);
                let linked = with_link(out, mark, url);
                inline_into(text, linked, out, depth + 1, pictures.as_deref_mut());
                end
            }),
            b'<' => {
                src[i + 1..].find('>').map(|n| &src[i + 1..i + 1 + n]).filter(|u| bare_url(u, 0) == Some(u.len())).map(
                    |url| {
                        push_text(out, &src[plain..i], mark);
                        let linked = with_link(out, mark, url);
                        push_text(out, url, linked);
                        i + url.len() + 2
                    },
                )
            }
            b'h' => bare_url(src, i).map(|len| {
                push_text(out, &src[plain..i], mark);
                let url = &src[i..i + len];
                let linked = with_link(out, mark, url);
                push_text(out, url, linked);
                i + len
            }),
            _ => None,
        };
        match consumed {
            Some(next) => {
                i = next;
                plain = next;
            }
            None => i += src[i..].chars().next().map_or(1, char::len_utf8),
        }
    }
    push_text(out, &src[plain..], mark);
}

/// `[text](url "title")` at `i`: the text, the URL and the index after it. A model writes a file's
/// name as it is, so blanks and pairs of brackets are part of it (`(My Files/offer (1).pdf)`), which
/// Markdown would have in `<` and `>`.
fn link_at(src: &str, i: usize) -> Option<(&str, &str, usize)> {
    let bytes = src.as_bytes();
    let mut depth = 0;
    let mut close = None;
    let mut j = i;
    while j < bytes.len() {
        match bytes[j] {
            b'\\' => j += 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(j);
                    break;
                }
            }
            _ => {}
        }
        j += 1;
    }
    let close = close?;
    let rest = src.get(close + 1..)?.strip_prefix('(')?;
    let end = target_end(rest)?;
    let url = without_title(rest[..end].trim());
    let url = url.trim_start_matches('<').trim_end_matches('>').trim();
    // A page's address has no blanks: what follows one is no part of it.
    let url = if bare_url(url, 0).is_some() { url.split([' ', '\t']).next().unwrap_or(url) } else { url };
    (!url.is_empty()).then_some((&src[i + 1..close], url, close + 2 + end + 1))
}

/// Where the bracket that closes a link's target stands: the one that pairs with the link's own on
/// that line, or the first there is when the name leaves one open.
fn target_end(rest: &str) -> Option<usize> {
    let mut open = 0usize;
    for (at, byte) in rest.bytes().enumerate() {
        match byte {
            b'(' => open += 1,
            b')' if open == 0 => return Some(at),
            b')' => open -= 1,
            b'\n' => break,
            _ => {}
        }
    }
    rest.find(')')
}

/// A link's target without the title in quotes after it (`a.md "The plan"`).
fn without_title(target: &str) -> &str {
    let titled = ['"', '\''].into_iter().find_map(|quote| {
        let title = target.strip_suffix(quote)?;
        let mut before = title.match_indices(quote).map(|(at, _)| &target[..at]);
        before.find(|before| before.ends_with([' ', '\t']))
    });
    titled.unwrap_or(target).trim_end()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marks(inline: &Inline) -> Vec<(&str, Mark)> {
        inline.spans.iter().map(|(r, m)| (&inline.text[r.clone()], *m)).collect()
    }

    #[test]
    fn inline_markup() {
        let i = parse_inline(r"**bold** *it* `co*de` ~~no~~ snake_case_name \*lit\* 2*3*4");
        // `*` may emphasise inside a word, as in CommonMark.
        assert_eq!(i.text, "bold it co*de no snake_case_name *lit* 234");
        let bold = Mark { strong: true, ..Mark::default() };
        let it = Mark { emphasis: true, ..Mark::default() };
        let code = Mark { code: true, ..Mark::default() };
        let strike = Mark { strike: true, ..Mark::default() };
        assert_eq!(marks(&i), [("bold", bold), ("it", it), ("co*de", code), ("no", strike), ("3", it)]);

        let nested = parse_inline("***both*** and **bold *inner***");
        assert_eq!(nested.text, "both and bold inner");
        assert!(nested.spans.iter().any(|(_, m)| m.strong && m.emphasis));
    }

    #[test]
    fn unmatched_markers_stay_literal() {
        for text in ["**streaming", "a * b", "`open", "~~x", "[half](", "_x"] {
            assert_eq!(parse_inline(text).text, text);
        }
    }

    #[test]
    fn a_windows_path_stands_as_written() {
        // Its backslashes are no escapes, and what is in it no emphasis.
        let i = parse_inline(r"in C:\Users\me\.config\_notes\*.md, not C:\gone\_x_ but \*lit\* and **C:\a\_b**");
        assert_eq!(i.text, r"in C:\Users\me\.config\_notes\*.md, not C:\gone\_x_ but *lit* and C:\a\_b");
        assert_eq!(marks(&i), [(r"C:\a\_b", Mark { strong: true, ..Mark::default() })]);
        // Written as Markdown asks, with each backslash twice, it is the same path.
        assert_eq!(parse_inline(r"C:\\Users\\me and C:\Users\me").text, r"C:\Users\me and C:\Users\me");
        // It ends where a path does: at a blank, or at what no path holds.
        let i = parse_inline(r"C:\a\_b`code` and abc:\_d_ and [C:\x\_y](C:\x\_y)");
        assert_eq!(i.text, r"C:\a\_bcode and abc:_d_ and C:\x\_y");
        assert_eq!(i.links, [r"C:\x\_y"]);
        // Forward slashes never were escapes; a drive alone is no path.
        assert_eq!(parse_inline("C:/a/*b* and C: \\_x").text, "C:/a/b and C: _x");
    }

    #[test]
    fn links() {
        let i = parse_inline("see [the **docs**](https://a.io/x \"t\") or https://b.io/y). <https://c.io>");
        assert_eq!(i.text, "see the docs or https://b.io/y). https://c.io");
        assert_eq!(i.links, ["https://a.io/x", "https://b.io/y", "https://c.io"]);
        let docs = i.spans.iter().find(|(r, _)| &i.text[r.clone()] == "docs").unwrap().1;
        assert!(docs.strong && docs.link == 1);
    }

    #[test]
    fn a_link_to_a_name_with_blanks_and_brackets() {
        for (target, url) in [
            ("docs/The plan.pdf", "docs/The plan.pdf"),
            ("docs/The plan - v2.pdf \"The plan\"", "docs/The plan - v2.pdf"),
            ("docs/The plan.pdf 'The plan'", "docs/The plan.pdf"),
            ("<docs/The plan.pdf>", "docs/The plan.pdf"),
            ("<docs/The plan.pdf> \"The plan\"", "docs/The plan.pdf"),
            (r"C:\My Files\offer (1).pdf", r"C:\My Files\offer (1).pdf"),
            ("Jerry's plan.pdf", "Jerry's plan.pdf"),
            ("https://a.io/x_(y)", "https://a.io/x_(y)"),
            ("https://a.io/x and more", "https://a.io/x"),
        ] {
            let i = parse_inline(&format!("see [it]({target}) (now)"));
            assert_eq!((i.text.as_str(), i.links.as_slice()), ("see it (now)", [url.to_owned()].as_slice()));
        }
        // A bracket the name leaves open, and nothing at all.
        assert_eq!(parse_inline("[it](a(b.md) and\n(more)").links, ["a(b.md"]);
        for none in ["[it]()", "[it]( )", "[it](\"", "[it]("] {
            assert!(parse_inline(none).links.is_empty(), "{none}");
        }
        // A picture's name too.
        let (_, pictures) = parse_paragraph("![one](My Files/screen (2).png)");
        assert_eq!(pictures[0].src, "My Files/screen (2).png");
    }

    #[test]
    fn blocks() {
        let doc =
            parse("# Title #\n\nPara one\nline two\n\n---\n> quoted\n> more\n\n```Rust extra\nfn main() {}\n\n```\n");
        assert_eq!(doc.len(), 5);
        assert!(matches!(&doc[0], Block::Heading { level: 1, text } if text.text == "Title"));
        assert!(matches!(&doc[1], Block::Paragraph(p) if p.text == "Para one\nline two"));
        assert_eq!(doc[2], Block::Rule);
        assert!(matches!(&doc[3], Block::Quote(inner) if inner.len() == 1));
        assert_eq!(doc[4], Block::Code { lang: "rust".into(), code: "fn main() {}\n".into(), closed: true });
    }

    #[test]
    fn a_document_that_grew_is_read_as_if_from_its_start() {
        // Lines that end, begin, or go on with what stands before them, each cut anywhere.
        const LINES: [&str; 22] = [
            "words",
            "",
            "- item",
            "  more of it",
            "    - inner",
            "1. first",
            "2. second",
            "> quote",
            "```rust",
            "```",
            "# Head",
            "---",
            "a | b",
            "--- | ---",
            "1 | 2",
            "- [ ] task",
            "![one](a.png)",
            "text ![two](b.png)",
            "* star",
            "\tindented",
            "10",
            "**bold é** `code`",
        ];
        let mut seed = 7u32;
        let mut next = |below: usize| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as usize % below
        };
        for _ in 0..300 {
            let text = (0..2 + next(9)).map(|_| LINES[next(LINES.len())]).collect::<Vec<_>>().join("\n");
            let (mut document, mut end) = (Document::default(), 0);
            while end < text.len() {
                end = (end + 1 + next(9)).min(text.len());
                end = (end..=text.len()).find(|at| text.is_char_boundary(*at)).unwrap_or(text.len());
                let before = document.blocks.clone();
                let same = document.read(&text[..end]);
                let fresh = parse(&text[..end]);
                assert_eq!(document.blocks, fresh, "{:?}", &text[..end]);
                assert_eq!(same, before.iter().zip(&fresh).take_while(|(a, b)| a == b).count(), "{:?}", &text[..end]);
            }
        }
        // Another text in its place (a reply that was taken back) is read whole.
        let mut document = Document::default();
        document.read("one\n\ntwo\n\nthree\n\nfour");
        for (text, same) in [("one\n\nother\n\nthree\n\nfour\n\nfive", 1), ("none", 0), ("", 0)] {
            assert_eq!(document.read(text), same);
            assert_eq!(document.blocks, parse(text));
        }
    }

    #[test]
    fn unterminated_fence_runs_to_the_end() {
        assert_eq!(
            parse("```py\nprint(1)"),
            [Block::Code { lang: "py".into(), code: "print(1)".into(), closed: false }]
        );
    }

    #[test]
    fn nested_lists_and_tasks() {
        let doc = parse("1. one\n2. two\n   - inner a\n   - [x] inner b\n     continued\n3. three\n\nafter");
        let [Block::List { start: Some(1), items }, Block::Paragraph(after)] = doc.as_slice() else {
            panic!("{doc:?}")
        };
        assert_eq!(after.text, "after");
        assert_eq!(items.len(), 3);
        let [Block::Paragraph(two), Block::List { start: None, items: inner }] = items[1].blocks.as_slice() else {
            panic!()
        };
        assert_eq!(two.text, "two");
        assert_eq!(inner[1].task, Some(true));
        assert!(matches!(&inner[1].blocks[0], Block::Paragraph(p) if p.text == "inner b\ncontinued"));
    }

    #[test]
    fn tables() {
        let doc = parse("| a | b |\n|:--|--:|\n| 1 | `x|y` |\n| 2 |\n\ntext");
        let Block::Table { align, header, rows } = &doc[0] else { panic!("{doc:?}") };
        assert_eq!(align, &[Align::Left, Align::Right]);
        assert_eq!(header[1].text, "b");
        assert_eq!(rows[0][1].text, "x|y");
        assert_eq!(rows[1].len(), 2, "short rows are padded");
        assert!(matches!(&doc[1], Block::Paragraph(p) if p.text == "text"));
    }

    #[test]
    fn rules_are_not_list_items() {
        assert_eq!(parse("* * *"), [Block::Rule]);
        assert!(matches!(&parse("**bold** start")[0], Block::Paragraph(_)));
    }

    #[test]
    fn pictures_follow_their_paragraph() {
        let doc = parse("Before and after:\n![before](shots/a.png)\n![after](shots/b.png)\nSame **light**.");
        let [Block::Paragraph(text), Block::Pictures(pictures)] = doc.as_slice() else { panic!("{doc:?}") };
        assert_eq!(text.text, "Before and after:\nSame light.");
        assert_eq!(marks(text), [("light", Mark { strong: true, ..Mark::default() })]);
        let srcs: Vec<_> = pictures.iter().map(|p| (p.alt.as_str(), p.src.as_str(), p.named)).collect();
        assert_eq!(srcs, [("before", "shots/a.png", false), ("after", "shots/b.png", false)]);

        // A paragraph of pictures only is no paragraph; each picture comes once.
        let doc = parse("![](a.png) ![](a.png)");
        assert!(matches!(doc.as_slice(), [Block::Pictures(p)] if p.len() == 1), "{doc:?}");

        // A code span naming one stays in the text too.
        let doc = parse("- `target/yard.png` (your angle)\n- `src/main.rs`");
        let Block::List { items, .. } = &doc[0] else { panic!("{doc:?}") };
        let [Block::Paragraph(first), Block::Pictures(named)] = items[0].blocks.as_slice() else { panic!("{doc:?}") };
        assert_eq!(first.text, "target/yard.png (your angle)");
        assert!(named[0].named && named[0].src == "target/yard.png");
        assert_eq!(items[1].blocks.len(), 1);

        // Headings and tables keep their text as it was.
        assert!(matches!(&parse("# ![x](a.png)")[0], Block::Heading { text, .. } if text.text == "!x"));
    }

    #[test]
    fn hostile_nesting_is_bounded() {
        let quotes = ">".repeat(100_000) + " x";
        assert!(!parse(&quotes).is_empty());
        let lists = "- ".repeat(50_000) + "x";
        assert!(!parse(&lists).is_empty());
        let links = "[".repeat(20_000) + &"x](u)".repeat(20_000);
        assert!(!parse_inline(&links).text.is_empty());
        let stars = "*".repeat(3) + &"_a ".repeat(10_000);
        assert!(!parse_inline(&stars).text.is_empty());
        let pictures = "*![".repeat(20_000) + &"](a.png)*".repeat(20_000);
        assert!(!parse(&pictures).is_empty());
    }
}
