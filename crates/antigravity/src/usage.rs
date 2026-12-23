//! What Antigravity's own `/usage` says of an account's quota.
//!
//! Google documents the command (since 1.5.31 `agy acp` offers it, and answers it without a turn of the model)
//! but not the words of its answer, which is Markdown for a person to read:
//!
//! ```text
//! ### Quota
//! - **Gemini Models**
//!   - Weekly Limit Remaining: 88% (resets 2026-12-30 14:29 CET)
//!   - Five Hour Limit Remaining: 40.5% (resets 2026-12-23 19:29 CET)
//! ```
//!
//! So it is read leniently: a line that is no limit is passed over, a limit without a share left is left out, and
//! a time that cannot be told is none. An answer that speaks of a quota in shares of which none is understood is
//! said to be one ([`Quota::Unread`]), never taken for an empty plan.

/// The most limits read of one answer; an account has four.
const MAX_LIMITS: usize = 16;
/// The longest name taken over, in characters.
const MAX_NAME: usize = 48;

/// What an answer to `/usage` says of an account's quota.
#[derive(Debug, Clone, PartialEq)]
pub enum Quota {
    /// Where each limit stands, in the order Antigravity gave them.
    Limits(Vec<Limit>),
    /// It names none: how the account signs in has no quota (an API key), or it could not be told just now.
    None,
    /// It speaks of a quota in words not known here.
    Unread,
}

/// A limit of an account: what a group of models may use in a stretch of time.
#[derive(Debug, Clone, PartialEq)]
pub struct Limit {
    /// The models that share it: `Gemini`, `Claude and GPT`. Empty when none were named.
    pub models: String,
    /// How long it counts.
    pub window: Window,
    /// How much of it is left, `0..=1`.
    pub left: f64,
    /// When it starts over, in Unix seconds, where that was said.
    pub resets: Option<u64>,
}

/// How long a [`Limit`] counts before it starts over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Window {
    /// Five hours.
    FiveHours,
    /// A week.
    Week,
    /// Another stretch, by the name Antigravity gives it.
    Other(String),
}

/// Reads the answer `text` to `/usage`. `local` turns a time of this computer's clock, written as Unix seconds
/// as if it were UTC, into the real ones: the times in the answer are the computer's own.
#[must_use]
pub fn read_quota(text: &str, local: impl Fn(u64) -> Option<u64>) -> Quota {
    let (mut limits, mut models) = (Vec::new(), String::new());
    let (mut in_quota, mut shares) = (false, false);
    for line in text.lines().map(str::trim) {
        if let Some(heading) = line.strip_prefix('#') {
            in_quota = heading.to_lowercase().contains("quota");
            continue;
        }
        if !in_quota {
            continue;
        }
        shares |= line.contains('%');
        let line = line.trim_start_matches(['-', '*', ' ']).trim_end_matches(['*', ' ', ':']);
        match line.split_once(": ") {
            Some((name, said)) => {
                let Some(left) = share(said) else { continue };
                if limits.len() < MAX_LIMITS {
                    let resets = said.split_once("(resets ").and_then(|(_, time)| moment(time, &local));
                    limits.push(Limit { models: models.clone(), window: window(name), left, resets });
                }
            }
            None if !line.is_empty() && !line.contains('%') => models = group(line),
            None => {}
        }
    }
    match (limits.is_empty(), shares) {
        (false, _) => Quota::Limits(limits),
        (true, true) => Quota::Unread,
        (true, false) => Quota::None,
    }
}

/// The share at the start of `said` (`40.5% (resets ...)`), `0..=1`.
fn share(said: &str) -> Option<f64> {
    let (number, _) = said.trim_start().split_once('%')?;
    let number: f64 = number.trim().parse().ok()?;
    number.is_finite().then(|| (number / 100.0).clamp(0.0, 1.0))
}

/// The models a group of limits is for, without the word that says they are models.
fn group(name: &str) -> String {
    let name = name.trim_matches(['*', ' ', ':']);
    let bare = match name.rsplit_once(' ') {
        Some((bare, last)) if last.eq_ignore_ascii_case("models") => bare,
        _ => name,
    };
    short(bare)
}

/// The window of the limit called `name` ("Weekly Limit Remaining").
fn window(name: &str) -> Window {
    let name = name.trim_matches(['*', ' ']);
    let lower = name.to_lowercase();
    if lower.starts_with("weekly") {
        Window::Week
    } else if ["five hour", "five-hour", "5-hour", "5 hour", "5h"].iter().any(|five| lower.starts_with(five)) {
        Window::FiveHours
    } else {
        let bare = lower.strip_suffix(" remaining").and_then(|bare| name.get(..bare.len()));
        Window::Other(short(bare.unwrap_or(name)))
    }
}

/// `name` at a length that can be shown, without what is no text.
fn short(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(MAX_NAME).collect::<String>().trim().to_owned()
}

/// The moment `time` starts with (`2026-12-30 14:29 CET)`), in Unix seconds. A zone given as an offset or as UTC
/// is taken at its word; by any other name (which may be several zones') it is this computer's.
fn moment(time: &str, local: impl Fn(u64) -> Option<u64>) -> Option<u64> {
    let time = time.split(')').next()?.trim();
    let mut words = time.split_whitespace();
    let (date, clock, zone) = (words.next()?, words.next()?, words.next().unwrap_or_default());
    let mut date = date.splitn(3, '-').map(number);
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let mut clock = clock.splitn(3, ':').map(number);
    let (hour, minute) = (clock.next()??, clock.next()??);
    let fits = (1970..=9999).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day);
    if !fits || hour > 23 || minute > 59 {
        return None;
    }
    let written = days(year, month, day) * 86_400 + hour * 3_600 + minute * 60;
    if matches!(zone, "UTC" | "GMT" | "Z") {
        return u64::try_from(written).ok();
    }
    match zone.as_bytes().first() {
        Some(sign @ (b'+' | b'-')) => {
            let digits: String = zone.chars().filter(char::is_ascii_digit).collect();
            let hours = number(digits.get(..2)?)?;
            let minutes = digits.get(2..4).and_then(number).unwrap_or(0);
            let ahead = (hours * 3_600 + minutes * 60) * if *sign == b'-' { -1 } else { 1 };
            u64::try_from(written - ahead).ok()
        }
        _ => local(u64::try_from(written).ok()?),
    }
}

/// A number of at most four digits.
fn number(digits: &str) -> Option<i64> {
    let plain = (1..=4).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit());
    if plain { digits.parse().ok() } else { None }
}

/// The days from 1 January 1970 to a date of the Gregorian calendar.
fn days(year: i64, month: i64, day: i64) -> i64 {
    // Counted from a March, so that a leap day is the last of its year.
    let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let leaps = year / 4 - year / 100 + year / 400;
    year * 365 + leaps + (month * 153 + 2) / 5 + day - 1 - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As Antigravity 1.6.3 answers in `agy acp`, with something used.
    const ANSWER: &str = "### Session\n- Context: 0 / 1048576 tokens (0%)\n- Total tokens: 0\n\n### Quota\n\
        - **Gemini Models**\n  - Weekly Limit Remaining: 88% (resets 2026-12-30 14:29 CET)\n  \
        - Five Hour Limit Remaining: 40.5% (resets 2026-12-23 19:29 CET)\n\
        - **Claude and GPT models**\n  - Weekly Limit Remaining: 100%\n  - Five Hour Limit Remaining: 0%";

    /// A clock an hour ahead of UTC.
    fn an_hour_ahead(written: u64) -> Option<u64> {
        written.checked_sub(3_600)
    }

    #[test]
    fn every_limit_is_read_with_its_models_and_its_time() {
        let Quota::Limits(limits) = read_quota(ANSWER, an_hour_ahead) else { panic!("not read") };
        let limit = |models: &str, window, left, resets| Limit { models: models.into(), window, left, resets };
        assert_eq!(
            limits,
            [
                limit("Gemini", Window::Week, 0.88, Some(1_798_637_340)),
                limit("Gemini", Window::FiveHours, 0.405, Some(1_798_050_540)),
                limit("Claude and GPT", Window::Week, 1.0, None),
                limit("Claude and GPT", Window::FiveHours, 0.0, None),
            ]
        );
    }

    #[test]
    fn an_answer_without_limits_is_no_plan_and_one_not_understood_says_so() {
        let of = |text: &str| read_quota(text, Some);
        // The session's own share (its context) is no quota.
        assert_eq!(of("### Session\n- Context: 10 / 100 tokens (10%)"), Quota::None);
        assert_eq!(of(""), Quota::None);
        assert_eq!(
            of("### Quota\n- **Gemini Models**\n  - Weekly Limit Remaining: quota info unavailable"),
            Quota::None
        );
        assert_eq!(of("### Quota\n| Weekly | 40% |\n"), Quota::Unread);
        // A limit that is counted, not shared out, is left out; the others stand.
        let counted = "## Your quota\n- Daily Limit Remaining: 40 remaining\n- Monthly Limit Remaining: 25%";
        let Quota::Limits(limits) = of(counted) else { panic!("not read") };
        assert_eq!(limits.len(), 1);
        assert_eq!((&limits[0].window, limits[0].left), (&Window::Other("Monthly Limit".into()), 0.25));
        assert_eq!(limits[0].models, "");
    }

    #[test]
    fn times_are_told_by_their_zone() {
        let noon = |zone: &str| moment(&format!("2026-12-23 12:00 {zone})"), an_hour_ahead);
        let utc = 1_798_027_200;
        assert_eq!((noon("UTC"), noon("CET"), noon("")), (Some(utc), Some(utc - 3_600), Some(utc - 3_600)));
        assert_eq!((noon("+0530"), noon("-03")), (Some(utc - 19_800), Some(utc + 10_800)));
        assert_eq!(moment("2024-02-29 00:00 UTC", Some), Some(1_709_164_800), "a leap day");
        assert_eq!(moment("1970-01-01 00:00 UTC", Some), Some(0));
        for odd in [
            "",
            "soon",
            "2026-13-01 10:00 UTC",
            "2026-12-23 25:00 UTC",
            "2026-12-23",
            "x-y-z 1:2",
            "-1-1-1 1:1",
            "2026-12-23 12:00 +",
            "1970-01-01 00:00 +0100",
            "99999999999-1-1 1:1 UTC",
            "\u{e9}\u{e9}-\u{e9} :",
        ] {
            assert_eq!(moment(odd, |_| None), None, "{odd}");
        }
    }

    #[test]
    fn hostile_answers_are_survived() {
        let many = format!("# Quota\n{}", "- a\u{7}\u{e9}: 1e999%\n- b: 5% (resets (((\n".repeat(500));
        let Quota::Limits(limits) = read_quota(&many, Some) else { panic!("not read") };
        assert_eq!((limits.len(), limits[0].left, limits[0].resets), (MAX_LIMITS, 0.05, None));
        let long = format!("# Quota\n- **{}**\n- {}: -5%", "\u{e9}".repeat(4_000), "\u{130}".repeat(4_000));
        let Quota::Limits(limits) = read_quota(&long, Some) else { panic!("not read") };
        assert_eq!((limits[0].models.chars().count(), limits[0].left), (MAX_NAME, 0.0));
    }
}
