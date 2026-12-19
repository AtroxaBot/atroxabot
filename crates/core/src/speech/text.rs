//! What is done to the words that were heard, without asking anyone: hesitations are left out, and so is
//! what the user wants left out, and the user's own names, words and signs are written the way the user
//! writes them.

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Before {
    /// Nothing that was seen: the text begins there, or the program does not say what it holds.
    #[default]
    Unseen,
    /// It is typed blind there, as a password is: nothing is added to what goes there.
    Blind,
    /// This character.
    Stands(char),
}

/// `said` as it is put after what stands `before` it in another program: with a space where [`after`]
/// says one is missing. `otherwise`: a space after it where nothing was seen before it, for the next words
/// to follow on.
#[must_use]
pub fn placed(said: &str, before: Before, otherwise: bool) -> String {
    match before {
        Before::Stands(last) => format!("{}{said}", after(last.encode_utf8(&mut [0; 4]), said)),
        Before::Unseen if otherwise => format!("{said} "),
        Before::Unseen | Before::Blind => said.to_owned(),
    }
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
            // Never across the end of a sentence or a comma.
            let gaps = places[at..at + count].windows(2).map(|pair| &text[pair[0].1..pair[1].0]);
            if gaps.into_iter().any(|gap| !gap.trim().is_empty()) {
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
        let after = |last| placed("and then", Before::Stands(last), false);
        assert_eq!(after('.'), " and then");
        assert_eq!(after('o'), " and then");
        assert_eq!((after(' '), after('\n'), after('(')), ("and then".into(), "and then".into(), "and then".into()));
        assert_eq!(after('/'), "and then", "in an address");
        assert_eq!(placed("今日は", Before::Stands('。'), false), "今日は", "no spaces are written there");
        assert_eq!(placed(", and then", Before::Stands('o'), false), ", and then");
        // Where something was seen, the user's own space is not needed: the next words find theirs.
        assert_eq!(placed("Hello.", Before::Stands(' '), true), "Hello.");
        assert_eq!(placed("Hello.", Before::Stands('.'), true), " Hello.");
        // Where nothing was, it is as the user chose; and nothing is ever added to what is typed blind.
        assert_eq!(placed("Hello.", Before::Unseen, true), "Hello. ");
        assert_eq!(placed("Hello.", Before::Unseen, false), "Hello.");
        assert_eq!(placed("hunter2", Before::Blind, true), "hunter2");
        // Three dictations in a row come out the same either way.
        let said = ["Hello.", "And then.", "So."];
        for answers in [true, false] {
            let mut there = String::new();
            for words in said {
                let before = there.chars().next_back().filter(|_| answers).map_or(Before::Unseen, Before::Stands);
                there += &placed(words, before, true);
            }
            assert_eq!(there.trim_end(), "Hello. And then. So.", "a program that answers: {answers}");
        }
    }

    #[test]
    fn letters_that_differ_are_counted() {
        assert_eq!(distance("kitten", "sitting", 3), 3);
        assert_eq!(distance("same", "same", 1), 0);
        assert_eq!(distance("a", "abcdef", 2), 3);
    }
}
