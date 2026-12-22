//! What the kinds of diagram share in how they are written: the words of a label, a colour by
//! its name, and the properties of a `style` line.

use crate::Line;
use crate::scene::{Dash, Paint};

/// The most characters kept of one label.
const LONGEST: usize = 400;

/// The lines as a kind reads them, each with its text: a Markdown string (`` "`…`" ``) may run on
/// over several lines, which are then read as one, numbered and set in as its first.
#[must_use]
pub fn unbroken<'a>(lines: &'a [Line<'a>]) -> Vec<(&'a Line<'a>, String)> {
    /// The most lines one string runs over before what is open is given up on.
    const LONGEST: usize = 40;
    let opens = |text: &str| text.matches("\"`").count() > text.matches("`\"").count();
    let mut out: Vec<(&Line, String)> = Vec::with_capacity(lines.len());
    let mut open = 0;
    for line in lines {
        match out.last_mut() {
            Some((_, joined)) if open > 0 && open < LONGEST => {
                joined.push('\n');
                joined.push_str(line.text);
                open = if opens(joined) { open + 1 } else { 0 };
            }
            _ => {
                out.push((line, line.text.to_owned()));
                open = usize::from(opens(line.text));
            }
        }
    }
    out
}

/// The words a label shows, from how it was written: without the quotes or backticks around
/// it, a `<br>` and a written `\n` as line breaks, other tags and Markdown's stars taken out,
/// and `#quot;`, `#35;` and `&amp;` as the characters they stand for.
#[must_use]
pub fn label(raw: &str) -> String {
    let mut text = raw.trim();
    for quote in ['"', '\'', '`'] {
        if text.len() >= 2 && text.starts_with(quote) && text.ends_with(quote) {
            text = text[1..text.len() - 1].trim();
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if out.chars().count() >= LONGEST {
            out.push('…');
            break;
        }
        let after = &rest[c.len_utf8()..];
        match c {
            '<' => {
                // A tag: a line break, or something only a browser would act on.
                let tag = after.find('>').map(|end| &after[..end]).filter(|tag| {
                    tag.len() <= 40 && tag.trim_start_matches('/').starts_with(|c: char| c.is_ascii_alphabetic())
                });
                if let Some(tag) = tag {
                    if tag.trim_end_matches('/').trim().eq_ignore_ascii_case("br") {
                        out.push('\n');
                    }
                    rest = &after[tag.len() + 1..];
                    continue;
                }
                out.push(c);
            }
            '\\' if after.starts_with('n') => {
                out.push('\n');
                rest = &after[1..];
                continue;
            }
            '#' | '&' => {
                if let Some((decoded, used)) = entity(c, after) {
                    out.push(decoded);
                    rest = &after[used..];
                    continue;
                }
                out.push(c);
            }
            '*' if after.starts_with('*') => {
                rest = &after[1..];
                continue;
            }
            _ => out.push(c),
        }
        rest = after;
    }
    let lines: Vec<&str> = out.lines().map(str::trim).collect();
    lines.join("\n").trim().to_owned()
}

/// The character an entity stands for (`#quot;`, `#35;`, `&amp;`, `&#x27;`), and how many bytes
/// of `after` (what follows its first character, `lead`) it takes.
fn entity(lead: char, after: &str) -> Option<(char, usize)> {
    let end = after.find(';').filter(|end| *end <= 8)?;
    let name = &after[..end];
    let numbered = |digits: &str, radix| u32::from_str_radix(digits, radix).ok().and_then(char::from_u32);
    let decoded = if let Some(decoded) = named(name) {
        decoded
    } else {
        // By number: `#35;` as Mermaid writes it, `&#35;` and `&#x23;` as HTML does.
        let digits = if lead == '&' { name.strip_prefix('#')? } else { name };
        match digits.strip_prefix(['x', 'X']) {
            Some(hex) => numbered(hex, 16)?,
            None => numbered(digits, 10)?,
        }
    };
    (!decoded.is_control()).then_some((decoded, end + 1))
}

/// The character an entity gives by name.
fn named(name: &str) -> Option<char> {
    Some(match name {
        "quot" => '"',
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "apos" => '\'',
        "nbsp" => ' ',
        "colon" => ':',
        "semi" => ';',
        "hash" => '#',
        _ => return None,
    })
}

/// Whether a `;` after `before` closes a character's code (`#9829;`, `&lt;`) and so ends no statement.
#[must_use]
pub fn in_code(before: &str) -> bool {
    let after = |lead: char| before.rfind(lead).map(|at| &before[at + 1..]);
    let short = |code: &str| (1..=8).contains(&code.len()) && code.chars().all(|c| c.is_ascii_alphanumeric());
    after('#').is_some_and(short) || after('&').and_then(named).is_some()
}

/// A name shown as it was written (what a node is called, where it was given no words of its
/// own): never longer than a label may be.
#[must_use]
pub fn name(raw: &str) -> String {
    match raw.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}…", &raw[..end]),
        None => raw.to_owned(),
    }
}

/// The most bytes kept of words that are told a line at a time (a note, a description).
const WHOLE: usize = 2400;

/// Adds `line` under `words`, which are told a line at a time.
///
/// # Errors
///
/// Where they are as long as they may be: nothing is added then.
pub fn add_line(words: &mut String, line: &str) -> Result<(), String> {
    let line = line.trim();
    if line.is_empty() {
        return Ok(());
    }
    if words.len() + line.len() > WHOLE {
        return Err("there is room for no more words here".to_owned());
    }
    if !words.is_empty() {
        words.push('\n');
    }
    words.push_str(line);
    Ok(())
}

/// The start of `text`, for saying what was not understood.
#[must_use]
pub fn clip(text: &str) -> String {
    text.chars().take(24).collect()
}

/// The colour `text` names: `#rgb`, `#rrggbb` (a transparency after it is ignored), `rgb(…)`,
/// or one of the names everyone uses.
#[must_use]
pub fn color(text: &str) -> Option<(u8, u8, u8)> {
    let text = text.trim().to_ascii_lowercase();
    if let Some(hex) = text.strip_prefix('#') {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let digit = |at: usize| u8::from_str_radix(&hex[at..=at], 16).ok();
        let pair = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
        return match hex.len() {
            3 | 4 => Some((digit(0)? * 17, digit(1)? * 17, digit(2)? * 17)),
            6 | 8 => Some((pair(0)?, pair(2)?, pair(4)?)),
            _ => None,
        };
    }
    if let Some(inner) = text.strip_prefix("rgb").map(|rest| rest.trim_start_matches('a')) {
        let inner = inner.trim().strip_prefix('(')?.strip_suffix(')')?;
        let mut parts = inner.split([',', ' ', '/']).filter(|part| !part.is_empty()).map(|part| {
            part.strip_suffix('%')
                .map_or_else(|| part.parse::<f32>().ok(), |share| share.parse::<f32>().ok().map(|share| share * 2.55))
                .filter(|value| value.is_finite())
                .map(|value| value.clamp(0.0, 255.0).round() as u8)
        });
        return Some((parts.next()??, parts.next()??, parts.next()??));
    }
    let named = match text.as_str() {
        "black" => (0, 0, 0),
        "white" => (255, 255, 255),
        "red" => (220, 38, 38),
        "green" => (22, 163, 74),
        "blue" => (37, 99, 235),
        "yellow" => (234, 179, 8),
        "orange" => (234, 88, 12),
        "purple" | "violet" => (147, 51, 234),
        "pink" => (236, 72, 153),
        "cyan" | "aqua" | "teal" => (8, 145, 178),
        "magenta" | "fuchsia" => (192, 38, 211),
        "brown" => (146, 64, 14),
        "gray" | "grey" => (128, 128, 128),
        "lightgray" | "lightgrey" | "silver" => (200, 200, 200),
        "darkgray" | "darkgrey" => (90, 90, 90),
        "lightblue" | "skyblue" => (125, 190, 240),
        "lightgreen" | "lime" => (130, 210, 130),
        "lightyellow" | "khaki" | "gold" => (240, 210, 110),
        "navy" | "darkblue" => (30, 58, 138),
        "darkgreen" => (21, 94, 51),
        "darkred" | "maroon" | "crimson" => (153, 27, 27),
        "indigo" => (79, 70, 229),
        "salmon" | "coral" | "tomato" => (240, 128, 100),
        _ => return None,
    };
    Some(named)
}

/// What a `style`, `classDef` or `linkStyle` line asks for. What it does not say stays `None`,
/// so that one can be laid over another.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Styling {
    /// The fill (`fill`).
    pub fill: Option<Paint>,
    /// The outline, or the line itself (`stroke`).
    pub stroke: Option<Paint>,
    /// The words (`color`).
    pub ink: Option<Paint>,
    /// The line's width (`stroke-width`), kept between half a pixel and six.
    pub width: Option<f32>,
    /// How the line is broken (`stroke-dasharray`).
    pub dash: Option<Dash>,
}

impl Styling {
    /// Reads `fill:#f96,stroke:#333,stroke-width:2px,color:white,stroke-dasharray: 5 5`. A
    /// property that is not one of these, or names no colour, is passed over.
    #[must_use]
    pub fn read(text: &str) -> Self {
        let mut styling = Self::default();
        for property in text.split([',', ';']) {
            let Some((name, value)) = property.split_once(':') else { continue };
            let value = value.trim();
            let paint = || match value {
                "none" | "transparent" => Some(Paint::None),
                _ => color(value).map(|(r, g, b)| Paint::Rgb(r, g, b)),
            };
            match name.trim().to_ascii_lowercase().as_str() {
                "fill" | "background" | "background-color" => styling.fill = paint().or(styling.fill),
                "stroke" | "border-color" => styling.stroke = paint().or(styling.stroke),
                "color" => styling.ink = paint().or(styling.ink),
                "stroke-width" => {
                    let width =
                        value.trim_end_matches("px").trim().parse::<f32>().ok().filter(|width| width.is_finite());
                    styling.width = width.map(|width| width.clamp(0.5, 6.0)).or(styling.width);
                }
                "stroke-dasharray" => {
                    // `5 5`, or `9\,5` as Mermaid has a comma written here.
                    let first = value
                        .split([' ', '\\'])
                        .next()
                        .and_then(|dash| dash.trim_end_matches("px").parse::<f32>().ok());
                    styling.dash = match first {
                        Some(dash) if dash <= 0.0 => Some(Dash::Solid),
                        Some(dash) if dash < 3.0 => Some(Dash::Dotted),
                        Some(_) => Some(Dash::Dashed),
                        None => styling.dash,
                    };
                }
                _ => {}
            }
        }
        styling
    }

    /// This styling with `other` laid over it: what `other` says wins.
    #[must_use]
    pub fn with(self, other: Self) -> Self {
        Self {
            fill: other.fill.or(self.fill),
            stroke: other.stroke.or(self.stroke),
            ink: other.ink.or(self.ink),
            width: other.width.or(self.width),
            dash: other.dash.or(self.dash),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_shows_the_words_it_was_written_for() {
        assert_eq!(label("  \"Hello <br/> world\"  "), "Hello\nworld");
        assert_eq!(label("`**Bold** and plain`"), "Bold and plain");
        assert_eq!(label("line one\\nline two<BR>three"), "line one\nline two\nthree");
        assert_eq!(label("<b>Loud</b> &amp; <i>quiet</i>"), "Loud & quiet");
        assert_eq!(label("#quot;quoted#quot; #35;1 &#x27;x&#39; a#colon;b"), "\"quoted\" #1 'x' a:b");
        // What only looks like a tag or an entity stays as it is.
        assert_eq!(label("a < b > c, x<y, R&D; #hash, 5 * 3"), "a < b > c, x<y, R&D; #hash, 5 * 3");
        assert_eq!(label("&#0; #7; <"), "&#0; #7; <");
        assert_eq!(label(""), "");
        let long = label(&"é".repeat(5000));
        assert_eq!(long.chars().count(), LONGEST + 1);
    }

    #[test]
    fn a_colour_is_read_however_it_is_written() {
        assert_eq!(color("#f96"), Some((255, 153, 102)));
        assert_eq!(color(" #FF9966 "), Some((255, 153, 102)));
        assert_eq!(color("#ff996680"), Some((255, 153, 102)));
        assert_eq!(color("rgb(255, 153, 102)"), Some((255, 153, 102)));
        assert_eq!(color("rgba(0 128 255 / 50%)"), Some((0, 128, 255)));
        assert_eq!(color("rgb(100%, 0%, 300)"), Some((255, 0, 255)));
        assert_eq!(color("White"), Some((255, 255, 255)));
        for none in ["", "#", "#12", "#ggg", "#ééé", "rgb(1,2)", "rgb(a,b,c)", "rgb(1,2,3", "nocolour", "url(x)"] {
            assert_eq!(color(none), None, "{none:?}");
        }
    }

    #[test]
    fn a_style_line_is_read_and_laid_over_another() {
        let read =
            Styling::read("fill:#f96, stroke: #333;stroke-width:12px,color:white,stroke-dasharray: 5 5,font-size:40px");
        assert_eq!(read.fill, Some(Paint::Rgb(255, 153, 102)));
        assert_eq!((read.stroke, read.ink), (Some(Paint::Rgb(51, 51, 51)), Some(Paint::Rgb(255, 255, 255))));
        assert_eq!((read.width, read.dash), (Some(6.0), Some(Dash::Dashed)));
        let over = read.with(Styling::read("fill:none,stroke-dasharray:1,stroke-width:NaN,stroke:nonsense"));
        assert_eq!((over.fill, over.dash, over.width), (Some(Paint::None), Some(Dash::Dotted), Some(6.0)));
        assert_eq!(over.stroke, read.stroke, "what names no colour changes nothing");
        assert_eq!(Styling::read("stroke-dasharray: 9\\,5,fill:#f96").dash, Some(Dash::Dashed));
        assert_eq!(Styling::read("just words, no:properties; :"), Styling::default());
    }
}
