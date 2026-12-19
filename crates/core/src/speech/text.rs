//! What is done to the words that were heard, without asking anyone: hesitations are left out, and so is
//! what the user wants left out, a line break is written where the user said one, and the user's own names,
//! words and signs are written the way the user writes them ([`finish`]). And how they are fitted to what
//! stands before the place they are put: the space between them, and the capital a model begins everything
//! it hears with ([`placed`], [`fitted`]).

use std::borrow::Cow;

use super::{OwnWord, Speech};

/// Hesitations that are no word of any language the models hear.
const FILLERS: [&str; 12] = ["uh", "uhh", "uhm", "uhmm", "ehm", "euh", "ahm", "erm", "hmm", "mhm", "äh", "ähm"];
/// Those that are a word elsewhere: German and Portuguese have an "um".
const ENGLISH_FILLERS: [&str; 3] = ["um", "umm", "mm"];
/// Words nobody writes twice, which are said twice while one thinks.
const TWICE: [&str; 22] = [
    "the", "a", "an", "to", "i", "and", "of", "we", "you", "it", "my", "de", "het", "een", "ik", "en", "van", "ich",
    "und", "je", "et", "le",
];
/// An own word of at least this many letters is recognised when one of them was heard wrong.
const LONG: usize = 7;
/// And from here when two were.
const LONGER: usize = 11;
/// An own word is looked for in at most this many words that were heard.
const SPAN: usize = 5;
/// What is said for a line break: the language it is said in, the words, and whether it is an empty line
/// that is meant. They are the words the systems' own dictation takes for it; a language's first are the
/// ones it is told by ([`break_words`]).
const BREAKS: [(&str, &str, bool); 18] = [
    ("en", "new line", false),
    ("en", "new paragraph", true),
    ("en", "newline", false),
    ("nl", "nieuwe regel", false),
    ("nl", "nieuwe alinea", true),
    ("de", "neue Zeile", false),
    ("de", "neuer Absatz", true),
    ("fr", "nouvelle ligne", false),
    ("fr", "nouveau paragraphe", true),
    ("es", "nueva línea", false),
    ("es", "nueva linea", false),
    ("es", "nuevo párrafo", true),
    ("es", "nuevo parrafo", true),
    ("it", "nuova riga", false),
    ("it", "nuovo paragrafo", true),
    ("pt", "nova linha", false),
    ("pt", "novo parágrafo", true),
    ("pt", "novo paragrafo", true),
];
/// A word before them that makes a line what is spoken of, and not asked for: "add a new line here".
const SPOKEN_OF: [&str; 32] = [
    "a", "the", "this", "that", "each", "every", "another", "per", "een", "de", "elke", "iedere", "eine", "die",
    "jede", "une", "la", "chaque", "un", "le", "ce", "cette", "una", "el", "cada", "esta", "il", "ogni", "uma", "um",
    "o", "essa",
];
/// What English writes with a capital wherever it stands, and a model's capital says nothing about: the
/// days and the months, but for the two that are words as well.
const NAMED: [&str; 17] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
    "january",
    "february",
    "april",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];
/// Words that say German is spoken, where the user speaks one of several languages: its nouns have a
/// capital of their own.
const GERMAN: [&str; 6] = ["und", "das", "ist", "nicht", "ich", "der"];

/// What is written for `heard`.
#[must_use]
pub fn finish(heard: &str, how: &Speech) -> String {
    // What the user wants left out, as its letters.
    let aside: Vec<String> = (how.words.iter().filter(|own| own.leaves_out()))
        .flat_map(|own| own.heard.iter().map(|heard| bare(heard)))
        .filter(|letters| !letters.is_empty())
        .collect();
    let text = heard.trim();
    let text = if how.fillers || !aside.is_empty() {
        left_out(text, &how.language, how.fillers, &aside)
    } else {
        text.to_owned()
    };
    let text = if how.breaks { broken(&text, &how.language) } else { text };
    own_words(&text, &how.words)
}

/// What goes between `before`, the text a dictation is put after, and the dictation: a space where one is
/// missing.
#[must_use]
pub fn after(before: &str, said: &str) -> &'static str {
    let open = |c: char| c.is_whitespace() || matches!(c, '(' | '[' | '{' | '"' | '\'' | '“' | '‘' | '/' | '@' | '#');
    let wide = |c: char| u32::from(c) >= 0x2E80;
    let (Some(last), Some(first)) = (before.chars().next_back(), said.chars().next()) else { return "" };
    let close = open(last) || first.is_whitespace() || trails(first) || (wide(last) && wide(first));
    if close { "" } else { " " }
}

/// What stands before the place a dictation is put, in another program.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Before {
    /// Nothing that was seen: the text begins there, or the program does not say what it holds.
    #[default]
    Unseen,
    /// It is typed blind there, as a password is: nothing is added to what goes there, and nothing of it
    /// is changed.
    Blind,
    /// It is a command line, which does not say what it holds either, and where a line break is the key
    /// that runs what stands there: none is written.
    Prompt,
    /// These few characters, the last of them right before it.
    Stands(String),
}

/// `tidied` between the line breaks `heard` begins and ends with: the user said them, and whoever tidies
/// a text leaves off what stands around it.
#[must_use]
pub fn framed(heard: &str, tidied: &str) -> String {
    let within = heard.trim_matches('\n');
    let (lead, trail) = heard.split_at(heard.find(within).unwrap_or_default());
    format!("{lead}{}{}", tidied.trim_matches('\n'), &trail[within.len()..])
}

/// What is said for a line break and for an empty line in `language`, to show: the English words where
/// the language's own are not known, or it is one of several.
#[must_use]
pub fn break_words(language: &str) -> (&'static str, &'static str) {
    let said = |paragraph: bool| {
        let own = BREAKS.iter().find(|(spoken, _, empty)| *spoken == language && *empty == paragraph);
        own.or_else(|| BREAKS.iter().find(|(_, _, empty)| *empty == paragraph)).map_or("", |(_, said, _)| said)
    };
    (said(false), said(true))
}

/// `said` as it is put after what stands `before` it in another program: with a space where [`after`]
/// says one is missing, and without its capital where a sentence goes on ([`fitted`]). Where nothing was
/// seen before it, it is as it was heard, with a space after it if the user wants one ([`Speech::space`])
/// for the next words to follow on.
#[must_use]
pub fn placed(said: &str, before: &Before, how: &Speech) -> String {
    let followed = |said: &str| {
        let space = how.space && !said.ends_with(char::is_whitespace);
        if space { format!("{said} ") } else { said.to_owned() }
    };
    match before {
        Before::Stands(text) => {
            let said = fitted(said, text, how);
            format!("{}{said}", after(text, &said))
        }
        Before::Prompt => {
            let lines: Vec<&str> = said.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
            followed(&lines.join(" "))
        }
        Before::Unseen => followed(said),
        Before::Blind => said.to_owned(),
    }
}

/// `said` as it is written after `before`, the text that ends where it is put: where a sentence goes on
/// there, without the capital a model begins everything it hears with, unless that capital is the word's
/// own. Where a sentence may begin, and wherever that cannot be told, `said` stays as it was heard.
#[must_use]
pub fn fitted<'a>(said: &'a str, before: &str, how: &Speech) -> Cow<'a, str> {
    let mut letters = said.chars();
    let Some(first) = letters.next().filter(|first| first.is_uppercase()) else { return Cow::Borrowed(said) };
    if !goes_on(before) || capital_is_its_own(said, how) {
        return Cow::Borrowed(said);
    }
    Cow::Owned(first.to_lowercase().chain(letters).collect())
}

/// Whether a sentence goes on after `before`: its last line ends in a letter, a comma or a semicolon,
/// with at most spaces behind that and what closes a quote or a bracket. Anything else may be where a
/// sentence begins.
fn goes_on(before: &str) -> bool {
    let line = before.rsplit(['\n', '\r']).next().unwrap_or_default();
    let line = line.trim_end().trim_end_matches(['"', '\'', '”', '’', ')', ']', '}', '»']);
    line.chars().next_back().is_some_and(|last| last.is_alphabetic() || matches!(last, ',' | ';'))
}

/// Whether the capital `said` begins with is its first word's own, wherever that stands: "I", a name of
/// the user's, an abbreviation, a letter, a day or a month, a word that has its capital further on in
/// `said` too, and every word of a language that writes its nouns with one.
fn capital_is_its_own(said: &str, how: &Speech) -> bool {
    let mut words = said.split_whitespace();
    let Some(first) = words.next() else { return true };
    // "Jerry's" is Jerry.
    let stem = |word: &str| bare(word.split(['\'', '’']).next().unwrap_or_default());
    let letters = stem(first);
    let english = matches!(how.language.as_str(), "en" | "");
    let nouns = match how.language.as_str() {
        "de" | "lb" => true,
        "" => said.split_whitespace().any(|word| GERMAN.contains(&bare(word).as_str())),
        _ => false,
    };
    // "OpenAI", "USB", "B12".
    let marked = first.chars().skip(1).any(|c| c.is_uppercase() || c.is_numeric());
    // "I" and "I'm", and a letter that is spoken of. Only "a" is a word besides.
    let letter = english && letters.chars().count() == 1 && letters != "a";
    let named = english && NAMED.contains(&letters.as_str());
    let own = how.words.iter().any(|own| {
        let word = own.word.trim();
        word.starts_with(char::is_uppercase) && word.split_whitespace().next().is_some_and(|word| stem(word) == letters)
    });
    // Further on it has its capital where no sentence begins: a name.
    let mut last = first;
    let again = words.any(|word| {
        let name = !ends(last) && word.starts_with(char::is_uppercase) && stem(word) == letters;
        last = word;
        name
    });
    nouns || marked || letter || named || own || again
}

/// The letters and digits of `word`, in lower case.
fn bare(word: &str) -> String {
    word.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Whether a sentence ends with `word`.
fn ends(word: &str) -> bool {
    word.trim_end_matches(['"', '”', '’', ')']).ends_with(['.', '?', '!', '…'])
}

/// Whether a sign stands against the word after it, as it does when it is typed: "@Jerry", "/help".
fn leads(sign: char) -> bool {
    matches!(sign, '(' | '[' | '{' | '“' | '‘' | '@' | '#' | '/' | '_')
}

/// Whether a sign stands against the word before it: "20%", `draw_main`.
fn trails(sign: char) -> bool {
    matches!(sign, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '”' | '’' | '%' | '…' | '_')
}

/// Which of `said`, the words of a line, are something the user wants left out: a run of whole words that
/// has the letters of one of `aside`, the longest there is. Nothing but letters stands in it, and at most
/// the end of a clause after it, so it is never found across two sentences or inside quotes.
fn set_aside(said: &[&str], aside: &[String]) -> Vec<bool> {
    let mut gone = vec![false; said.len()];
    if aside.is_empty() {
        return gone;
    }
    let whole =
        |word: &str| !word.is_empty() && word.chars().all(|c| c.is_alphanumeric() || matches!(c, '\'' | '’' | '-'));
    let mut at = 0;
    while at < said.len() {
        let run = (1..=SPAN.min(said.len() - at)).rev().find(|count| {
            let run = &said[at..at + count];
            let Some((last, before)) = run.split_last() else { return false };
            let last = last.trim_end_matches(['.', ',', ';', ':', '!', '?', '…']);
            before.iter().all(|word| whole(word))
                && whole(last)
                && aside.contains(&run.iter().map(|word| bare(word)).collect::<String>())
        });
        let count = run.unwrap_or(1);
        gone[at..at + count].fill(run.is_some());
        at += count;
    }
    gone
}

/// `text` without what nobody meant to say: hesitations and words said twice by accident where `slips`,
/// and whatever has the letters of one of `aside`. The sentence it stood in stays one.
fn left_out(text: &str, language: &str, slips: bool, aside: &[String]) -> String {
    let english = language == "en"
        || language.is_empty()
            && text.split_whitespace().any(|word| matches!(bare(word).as_str(), "the" | "and" | "is"));
    let filler = |word: &str| {
        // "Uh-huh" and "UM" in capitals are meant.
        let plain = word.chars().all(|c| c.is_alphabetic() || matches!(c, '.' | ',' | '…' | '?' | '!' | '-'));
        let bare = bare(word);
        let shouted = word.chars().filter(|c| c.is_alphabetic()).all(char::is_uppercase);
        let hesitation = FILLERS.contains(&bare.as_str()) || english && ENGLISH_FILLERS.contains(&bare.as_str());
        plain && hesitation && !shouted
    };
    let mut lines = Vec::new();
    for line in text.lines() {
        let said: Vec<&str> = line.split_whitespace().collect();
        let gone = set_aside(&said, aside);
        let mut words: Vec<String> = Vec::new();
        // The word left out began a sentence, so the next one does.
        let mut capital = false;
        for (word, gone) in said.into_iter().zip(gone) {
            if gone || slips && filler(word) {
                let begins = words.last().is_none_or(|last| ends(last));
                capital |= begins && word.chars().next().is_some_and(char::is_uppercase);
                // "I think, uh." ends where the word that stays does.
                if let Some(last) = words.last_mut()
                    && ends(word)
                    && !ends(last)
                {
                    let stays = last.trim_end_matches([',', ';', ':']).len();
                    last.truncate(stays);
                    last.extend(word.chars().filter(|c| matches!(c, '.' | '?' | '!' | '…')));
                }
                continue;
            }
            let twice = slips
                && words.last().is_some_and(|last| {
                    // "the the", not "the. The".
                    let plain = last.chars().all(|c| c.is_alphabetic() || c == ',');
                    plain && bare(last) == bare(word) && TWICE.contains(&bare(word).as_str())
                });
            if twice {
                // The second one stays: what follows belongs to it.
                if let Some(last) = words.last_mut() {
                    let first = last.chars().next().filter(|c| c.is_uppercase());
                    *last = first.map_or_else(|| word.to_owned(), |_| capitalised(word));
                }
                continue;
            }
            words.push(if capital { capitalised(word) } else { word.to_owned() });
            capital = false;
        }
        lines.push(words.join(" "));
    }
    lines.join("\n")
}

/// `text` with a line break where one was said ("new line") and an empty line where a paragraph was, in
/// the `language` that is spoken or in English. The break takes the place of the words: a comma the model
/// wrote before them goes, a sentence that ended with them ends before them, and what follows begins with a
/// capital. Where they are what is spoken of ("add a new line"), they stay words.
fn broken(text: &str, language: &str) -> String {
    let asked_by: Vec<(Vec<String>, &str)> = BREAKS
        .iter()
        .filter(|(spoken, ..)| language.is_empty() || *spoken == language || *spoken == "en")
        .map(|(_, said, paragraph)| (said.split(' ').map(bare).collect(), if *paragraph { "\n\n" } else { "\n" }))
        .collect();
    let alone = |word: &str| !word.is_empty() && word.chars().all(char::is_alphabetic);
    let mut written = String::with_capacity(text.len());
    let (mut found, mut capital) = (false, false);
    for (number, line) in text.split('\n').enumerate() {
        if number > 0 {
            written.push('\n');
        }
        let said: Vec<&str> = line.split_whitespace().collect();
        let mut at = 0;
        while at < said.len() {
            let spoken_of = at > 0 && alone(said[at - 1]) && SPOKEN_OF.contains(&bare(said[at - 1]).as_str());
            let asked = asked_by.iter().filter(|_| !spoken_of).find(|(words, _)| {
                let Some((last, others)) = said.get(at..at + words.len()).and_then(<[&str]>::split_last) else {
                    return false;
                };
                let last = last.trim_end_matches(['.', ',', ';', ':', '!', '?', '…']);
                let whole = others.iter().all(|word| alone(word)) && alone(last);
                whole && others.iter().chain([&last]).zip(words).all(|(word, wanted)| bare(word) == *wanted)
            });
            let Some((words, line_break)) = asked else {
                if !(written.is_empty() || written.ends_with('\n')) {
                    written.push(' ');
                }
                if capital {
                    written.push_str(&capitalised(said[at]));
                } else {
                    written.push_str(said[at]);
                }
                capital = false;
                at += 1;
                continue;
            };
            // A comma before them only set them apart: it says nothing where a line ends.
            let apart = written.ends_with(',');
            written.truncate(written.trim_end_matches(',').len());
            // Without one, a sentence the model ended with them ends before them.
            if !apart && written.ends_with(char::is_alphanumeric) {
                let asked_with = said[at + words.len() - 1];
                written.extend(asked_with.chars().filter(|c| matches!(c, '.' | '?' | '!' | '…')));
            }
            written.push_str(line_break);
            (found, capital) = (true, true);
            at += words.len();
        }
    }
    if found { written } else { text.to_owned() }
}

/// `word` with a capital.
fn capitalised(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

/// Writes the user's own words as the user does: where the same letters were heard ("a troxa bot"), where
/// something stands that the user said is heard instead, and where a long one is a letter off. A sign has
/// no letters to be heard as: it is written only for what the user said stands for it ("at sign"), and
/// against the word it belongs to ([`leads`], [`trails`]).
fn own_words(text: &str, words: &[OwnWord]) -> String {
    // What to look for, what to write, and how many letters may be off.
    let mut wanted: Vec<(String, &str, usize)> = Vec::new();
    for own in words {
        let word = own.word.trim();
        // Nothing to write: that is left out before this (`left_out`).
        if word.is_empty() {
            continue;
        }
        let letters = bare(word);
        let off = match letters.chars().count() {
            count if count >= LONGER => 2,
            count if count >= LONG => 1,
            _ => 0,
        };
        wanted.extend(own.heard.iter().map(|heard| (bare(heard), word, 0)).filter(|(heard, ..)| !heard.is_empty()));
        if !letters.is_empty() {
            wanted.push((letters, word, off));
        }
    }
    if wanted.is_empty() {
        return text.to_owned();
    }
    // Each word's place in the text, without the punctuation around it.
    let places: Vec<(usize, usize)> = text
        .split_whitespace()
        .filter_map(|word| {
            let start = word.as_ptr() as usize - text.as_ptr() as usize;
            let first = word.find(char::is_alphanumeric)?;
            let last = word.rfind(char::is_alphanumeric)?;
            let end = last + word[last..].chars().next()?.len_utf8();
            Some((start + first, start + end))
        })
        .collect();
    let (mut written, mut upto, mut at) = (String::with_capacity(text.len()), 0, 0);
    while at < places.len() {
        let start = places[at].0;
        // The longest run of words that is one of the user's.
        let found = (1..=SPAN.min(places.len() - at)).rev().find_map(|count| {
            let end = places[at + count - 1].1;
            let run = &text[start..end];
            // Never across the end of a sentence, a comma or a line.
            let gaps = places[at..at + count].windows(2).map(|pair| &text[pair[0].1..pair[1].0]);
            if gaps.into_iter().any(|gap| gap.contains('\n') || !gap.trim().is_empty()) {
                return None;
            }
            let letters = bare(run);
            let exact = wanted.iter().find(|(heard, ..)| *heard == letters);
            exact
                .map(|(_, word, _)| (count, end, (*word).to_owned()))
                .or_else(|| wanted.iter().find_map(|own| Some((count, end, nearly(&letters, own)?))))
        });
        let Some((count, end, word)) = found else {
            at += 1;
            continue;
        };
        written.push_str(&text[upto..start]);
        upto = end;
        if !word.chars().any(char::is_alphanumeric) {
            // Within the line: a sign never joins two lines.
            if word.starts_with(trails) {
                written.truncate(written.trim_end_matches([' ', '\t']).len());
            }
            if word.ends_with(leads) {
                upto = text.len() - text[end..].trim_start_matches([' ', '\t']).len();
            }
        }
        written.push_str(&word);
        at += count;
    }
    written.push_str(&text[upto..]);
    written
}

/// What to write for `heard` when it is all but a letter or two what is wanted.
fn nearly(heard: &str, (wanted, word, off): &(String, &str, usize)) -> Option<String> {
    if *off == 0 || heard.chars().next() != wanted.chars().next() {
        return None;
    }
    // Its plural, or what belongs to it, is not a mistake.
    if let Some(rest) = heard.strip_prefix(wanted.as_str())
        && matches!(rest, "s" | "en" | "n" | "e")
    {
        return None;
    }
    (distance(heard, wanted, *off) <= *off).then(|| (*word).to_owned())
}

/// How many letters `a` and `b` differ in; anything over `most` once it is more than that.
fn distance(a: &str, b: &str, most: usize) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > most {
        return most + 1;
    }
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, letter) in a.iter().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, other) in b.iter().enumerate() {
            let cost = if letter == other { corner } else { 1 + corner.min(row[j]).min(row[j + 1]) };
            corner = row[j + 1];
            row[j + 1] = cost;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own(word: &str, heard: &[&str]) -> OwnWord {
        OwnWord { word: word.into(), heard: heard.iter().map(|heard| (*heard).to_owned()).collect() }
    }

    fn without_fillers(text: &str, language: &str) -> String {
        left_out(text, language, true, &[])
    }

    #[test]
    fn what_the_user_wants_left_out_is_and_the_sentence_stays_one() {
        let words = vec![own("", &["you know", "I mean"]), own(" ", &["basically"]), own("", &[])];
        let how = Speech { fillers: false, words, ..Speech::default() };
        let write = |text| finish(text, &how);
        assert_eq!(write("It is, you know, the one from yesterday."), "It is, the one from yesterday.");
        assert_eq!(write("You know, it works."), "It works.");
        assert_eq!(write("It works, you know."), "It works.");
        assert_eq!(write("Does it work, You Know?"), "Does it work?");
        assert_eq!(write("Basically I mean it is done."), "It is done.");
        assert_eq!(write("So you-know it runs"), "So it runs");
        assert_eq!(write("You know."), "");
        // Not across the end of a sentence, not in quotes, and nothing else: the slips are off.
        for text in ["Do you. Know that?", "\"You know\" is said a lot.", "Um, the the basics."] {
            assert_eq!(write(text), text);
        }
        // With the slips, in one go.
        let how = Speech { fillers: true, ..how.clone() };
        assert_eq!(finish("Uh, you know, it is the the last one.", &how), "It is the last one.");
    }

    #[test]
    fn a_sign_is_written_for_what_stands_for_it_and_against_its_word() {
        let words = [
            own("@", &["at sign"]),
            own("/", &["slash"]),
            own("_", &["underscore"]),
            own("%", &["percent"]),
            own("→", &["arrow"]),
            own("(", &["open bracket"]),
            own(")", &["close bracket"]),
            own("#", &[]),
        ];
        let write = |text| own_words(text, &words);
        assert_eq!(write("Ask at sign Jerry about it."), "Ask @Jerry about it.");
        assert_eq!(write("Type slash help, then draw underscore main."), "Type /help, then draw_main.");
        assert_eq!(write("About 20 percent, A arrow B."), "About 20%, A → B.");
        assert_eq!(write("It works open bracket mostly close bracket."), "It works (mostly).");
        assert_eq!(write("One\nslash two"), "One\n/two", "never across lines");
        assert_eq!(write("At-sign, Slash"), "@, /");
        // A sign has no letters: it is never looked for by itself.
        assert_eq!(write("Issue # 4 @ home"), "Issue # 4 @ home");
    }

    #[test]
    fn hesitations_are_left_out_and_the_sentence_stays_one() {
        let clean = |text| without_fillers(text, "en");
        assert_eq!(clean("Uh, so I think, um, we should go."), "So I think, we should go.");
        assert_eq!(clean("We should go, uh."), "We should go.");
        assert_eq!(clean("Is it, erm?"), "Is it?");
        assert_eq!(clean("Uh."), "");
        assert_eq!(clean("Go to the the shop and and buy I I don't know."), "Go to the shop and buy I don't know.");
        assert_eq!(clean("The the shop."), "The shop.");
        // What is meant stays.
        for text in ["That that is, is.", "It was very very good.", "Uh-huh.", "The umbrella hums.", "UM is a school."]
        {
            assert_eq!(clean(text), text);
        }
        assert_eq!(clean("One.\n\nTwo, um, three."), "One.\n\nTwo, three.");
    }

    #[test]
    fn a_hesitation_that_is_a_word_elsewhere_stays_there() {
        assert_eq!(without_fillers("Um acht Uhr, ähm, gehe ich.", "de"), "Um acht Uhr, gehe ich.");
        assert_eq!(without_fillers("Um homem.", ""), "Um homem.");
        assert_eq!(without_fillers("Die die daar staan.", "nl"), "Die die daar staan.");
        assert_eq!(without_fillers("Um, the car is here.", ""), "The car is here.");
    }

    #[test]
    fn own_words_are_written_as_the_user_writes_them() {
        let words =
            [own("AtroxaBot", &["a trucks a bot"]), own("wgpu", &["W GPU"]), own("Jerry's", &[]), own("", &["x"])];
        let write = |text| own_words(text, &words);
        assert_eq!(write("Open a troxa bot, please."), "Open AtroxaBot, please.");
        assert_eq!(write("I like Atrox Abot."), "I like AtroxaBot.");
        assert_eq!(write("I like A trucks a bot!"), "I like AtroxaBot!");
        assert_eq!(write("(atroxabat)"), "(AtroxaBot)", "a letter off");
        assert_eq!(write("Use w gpu. Jerrys idea."), "Use wgpu. Jerry's idea.");
        assert_eq!(write("Atrox. A bot."), "Atrox. A bot.", "never across sentences");
        assert_eq!(write("Two AtroxaBots"), "Two AtroxaBots", "its plural is no mistake");
        assert_eq!(write("Ça va, 今日は"), "Ça va, 今日は");
    }

    #[test]
    fn a_short_own_word_is_only_itself() {
        let words = [own("Claude", &["cloud code"])];
        assert_eq!(own_words("The clause in claude about cloud code.", &words), "The clause in Claude about Claude.");
    }

    #[test]
    fn a_dictation_is_put_after_what_is_there() {
        assert_eq!(after("", "Hello"), "");
        assert_eq!(after("Hello.", "There"), " ");
        assert_eq!(after("Hello ", "There"), "");
        assert_eq!(after("(", "There"), "");
        assert_eq!(after("今日", "は"), "");
        assert_eq!(after("line\n", "There"), "");
        assert_eq!(after("Hello", ", there"), "", "what closes stays against the word");
        assert_eq!((after("20", "%"), after("draw", "_main"), after("Hello", "@Jerry")), ("", "", " "));
    }

    #[test]
    fn a_dictation_is_put_after_what_another_program_says_stands_there() {
        let (plain, spaced) = (Speech::default(), Speech { space: true, ..Speech::default() });
        let stands = |text: &str| Before::Stands(text.to_owned());
        let after = |text| placed("and then", &stands(text), &plain);
        assert_eq!(after("home."), " and then");
        assert_eq!(after("o"), " and then");
        assert_eq!(
            (after("so "), after("so\n"), after("(")),
            ("and then".into(), "and then".into(), "and then".into())
        );
        assert_eq!(after("/"), "and then", "in an address");
        assert_eq!(placed("今日は", &stands("。"), &plain), "今日は", "no spaces are written there");
        assert_eq!(placed(", and then", &stands("o"), &plain), ", and then");
        // Where something was seen, the user's own space is not needed: the next words find theirs.
        assert_eq!(placed("Hello.", &stands(". "), &spaced), "Hello.");
        assert_eq!(placed("Hello.", &stands("."), &spaced), " Hello.");
        // Where nothing was, it is as the user chose; and nothing is ever added to what is typed blind.
        assert_eq!(placed("Hello.", &Before::Unseen, &spaced), "Hello. ");
        assert_eq!(placed("Hello.", &Before::Unseen, &plain), "Hello.");
        assert_eq!(placed("Hello.\n", &Before::Unseen, &spaced), "Hello.\n", "a new line needs no space");
        assert_eq!(placed("Hunter2", &Before::Blind, &spaced), "Hunter2");
        // Three dictations in a row come out the same either way.
        let said = ["Hello.", "And then.", "So."];
        for answers in [true, false] {
            let mut there = String::new();
            for words in said {
                let before = if answers && !there.is_empty() { stands(&there) } else { Before::Unseen };
                there += &placed(words, &before, &spaced);
            }
            assert_eq!(there.trim_end(), "Hello. And then. So.", "a program that answers: {answers}");
        }
    }

    #[test]
    fn a_line_break_is_no_key_pressed_in_a_command_line() {
        let (plain, spaced) = (Speech::default(), Speech { space: true, ..Speech::default() });
        assert_eq!(placed("List them.\nThen stop.\n\n", &Before::Prompt, &plain), "List them. Then stop.");
        assert_eq!(placed("\nList them.", &Before::Prompt, &spaced), "List them. ");
        assert_eq!(placed("And then", &Before::Prompt, &plain), "And then", "nothing of it is seen");
    }

    #[test]
    fn a_sentence_that_goes_on_gets_no_capital() {
        let how =
            Speech { words: vec![own("Jerry", &[]), own("New York", &[]), own("wgpu", &[])], ..Speech::default() };
        let put = |before: &str, said: &str| placed(said, &Before::Stands(before.to_owned()), &how);
        assert_eq!(put("We went home", "And then we slept."), " and then we slept.");
        assert_eq!(put("home, ", "And then."), "and then.");
        assert_eq!(put("he said (twice) ", "That it works."), "that it works.");
        assert_eq!(put("the \"fix\" ", "Works."), "works.");
        assert_eq!(put("and ", "A thing."), "a thing.");
        assert_eq!(put("and ", "May I?"), "may I?");
        assert_eq!(put("et ", "Élan."), "élan.");
        // Where a sentence may begin, and where that cannot be told, it is as it was heard.
        let begins = [
            "home. ", "home.\" ", "Really? ", "home.\n", "word\n", "Note: ", "- ", "1) ", "step 2 ", "        ", "😀 ",
        ];
        for before in begins {
            assert_eq!(put(before, "And then."), "And then.", "after {before:?}");
        }
        assert_eq!((put("(", "And then."), put("home.", "And then.")), ("And then.".into(), " And then.".into()));
        // A capital that is the word's own stays.
        let own = [
            "I think so.",
            "I'm sure.",
            "Jerry said so.",
            "Jerry’s idea.",
            "New York is far.",
            "OpenAI did.",
            "USB works.",
            "B12 helps.",
            "Monday is fine.",
            "X marks it.",
            "Berlin is far, and Berlin is big.",
        ];
        for said in own {
            assert_eq!(put("and ", said), said);
        }
        assert_eq!(put("and ", "Berlin is far. Berlin is big."), "berlin is far. Berlin is big.", "nothing says so");
        // What begins with no capital has none to lose, and a line break begins a line.
        assert_eq!((put("and ", "wgpu draws."), put("and ", "\nThen.")), ("wgpu draws.".into(), "\nThen.".into()));
    }

    #[test]
    fn a_language_keeps_the_capitals_that_are_its_own() {
        let speaks = |language: &str| Speech { language: language.to_owned(), ..Speech::default() };
        let put = |language: &str, said: &str| placed(said, &Before::Stands("x, ".to_owned()), &speaks(language));
        // German writes every noun with one.
        assert_eq!(put("de", "Hunde bellen."), "Hunde bellen.");
        assert_eq!(put("", "Hunde sind das nicht."), "Hunde sind das nicht.");
        // "I" is English's.
        assert_eq!((put("nl", "Ik denk het."), put("it", "I ragazzi.")), ("ik denk het.".into(), "i ragazzi.".into()));
        assert_eq!(
            (put("", "I think so."), put("nl", "Maandag kan."), put("", "Friday works.")),
            ("I think so.".into(), "maandag kan.".into(), "Friday works.".into())
        );
    }

    #[test]
    fn a_line_break_is_written_where_one_was_said() {
        let how = Speech { breaks: true, ..Speech::default() };
        let write = |text| finish(text, &how);
        assert_eq!(write("Buy milk. New line. Buy eggs."), "Buy milk.\nBuy eggs.");
        assert_eq!(write("Milk, new line, eggs, new line, bread."), "Milk\nEggs\nBread.");
        assert_eq!(
            write("I will be there at five new line. Thanks, Jerry."),
            "I will be there at five.\nThanks, Jerry."
        );
        assert_eq!(write("Hi John, new paragraph. Thanks for the update."), "Hi John\n\nThanks for the update.");
        assert_eq!(write("Is that so new line? yes."), "Is that so?\nYes.");
        assert_eq!(write("One newline two New Line New Line three"), "One\nTwo\n\nThree");
        assert_eq!(write("Item one new line item two"), "Item one\nItem two");
        assert_eq!(write("New line. Second thing."), "\nSecond thing.");
        assert_eq!(write("That is all. New paragraph."), "That is all.\n\n");
        assert_eq!(write("Uh, new line."), "\n");
        // Where it is what is spoken of, it stays what was said.
        let spoken_of = [
            "Add a new line to the file.",
            "Start each new paragraph with a capital.",
            "\"New line\" is what I say.",
            "Two new lines.",
            "A new-line sign.",
            "The new linens are here.",
        ];
        for text in spoken_of {
            assert_eq!(write(text), text);
        }
        // And nothing of it happens before the user wants it.
        let text = "Buy milk. New line. Buy eggs.";
        assert_eq!(finish(text, &Speech::default()), text);
    }

    #[test]
    fn a_line_break_is_said_in_the_language_that_is_spoken() {
        let speaks = |language: &str| Speech { breaks: true, language: language.to_owned(), ..Speech::default() };
        let dutch = "Melk, nieuwe regel, eieren. Nieuwe alinea. Tot morgen.";
        assert_eq!(finish(dutch, &speaks("nl")), "Melk\nEieren.\n\nTot morgen.");
        assert_eq!(finish(dutch, &speaks("")), "Melk\nEieren.\n\nTot morgen.");
        assert_eq!(finish(dutch, &speaks("en")), dutch);
        assert_eq!(finish("Een nieuwe regel toevoegen.", &speaks("nl")), "Een nieuwe regel toevoegen.");
        // English is understood everywhere.
        assert_eq!(finish("Melk. New line. Eieren.", &speaks("nl")), "Melk.\nEieren.");
        assert_eq!(finish("Milch. Neue Zeile. Eier, neuer Absatz, Brot.", &speaks("de")), "Milch.\nEier\n\nBrot.");
        assert_eq!(finish("Lait. Nouvelle ligne. Œufs.", &speaks("fr")), "Lait.\nŒufs.");
        assert_eq!(finish("Leche, nueva línea, huevos, nuevo parrafo, pan.", &speaks("es")), "Leche\nHuevos\n\nPan.");
        // What the user is told to say is what is understood.
        assert_eq!(break_words("en"), ("new line", "new paragraph"));
        assert_eq!((break_words("de"), break_words("")), (("neue Zeile", "neuer Absatz"), break_words("en")));
        assert_eq!(break_words("ja"), break_words("en"));
        for (language, ..) in BREAKS {
            let (line, paragraph) = break_words(language);
            let said = format!("One. {line}. Two, {paragraph}, three.");
            assert_eq!(finish(&said, &speaks(language)), "One.\nTwo\n\nThree.", "in {language}");
        }
    }

    #[test]
    fn what_is_tidied_keeps_the_line_breaks_around_it() {
        assert_eq!(framed("\nOne two.\n\n", "One, two."), "\nOne, two.\n\n");
        assert_eq!(framed("One two.", "\nOne, two.\n"), "One, two.");
        assert_eq!(framed("One.\nTwo.\n", "One.\nTwo."), "One.\nTwo.\n");
        assert_eq!((framed("\n\n", ""), framed("", "One.")), ("\n\n".into(), "One.".into()));
    }

    #[test]
    fn an_own_word_is_never_found_across_a_line() {
        let words = [own("AtroxaBot", &[])];
        assert_eq!(own_words("Open a troxa\nbot now, a troxa bot.", &words), "Open a troxa\nbot now, AtroxaBot.");
    }

    #[test]
    fn letters_that_differ_are_counted() {
        assert_eq!(distance("kitten", "sitting", 3), 3);
        assert_eq!(distance("same", "same", 1), 0);
        assert_eq!(distance("a", "abcdef", 2), 3);
    }
}
