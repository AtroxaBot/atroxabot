//! What the app tells the user through the operating system while they look
//! elsewhere: an agent is done, waits for a yes or an answer, failed, or ran
//! out of usage.
//!
//! The shell says what happened ([`Notice`], only for the kinds the settings
//! leave on); the app decides whether the user needs telling ([`When::tells`])
//! and hands it to the system: on Windows through the tray icon
//! (`tray::Tray::notify`), elsewhere through the program each system ships for
//! it (`platform::notify`). Nothing here reads a conversation: a notice is
//! made of the few words it is given.

use atroxabot_core::Notifications;

use crate::ui::icon;

/// What the notifications the system still shows or lists lead to. Windows says that one was
/// clicked, never which: only while all of them are about one session does a click open it.
#[derive(Debug, Default, PartialEq, Eq)]
pub enum Leads {
    /// None is out.
    #[default]
    Nowhere,
    /// All that are out are about this agent and session; `None` is the window alone (a test).
    To(Option<(String, String)>),
    /// They are about several: a click only brings the window back.
    Apart,
}

impl Leads {
    /// Another notification is out, about `session`.
    #[cfg_attr(not(windows), allow(dead_code, reason = "only Windows tells the app of a click"))]
    pub fn add(&mut self, session: Option<(String, String)>) {
        *self = match std::mem::take(self) {
            Self::Nowhere => Self::To(session),
            Self::To(known) if known == session => Self::To(known),
            Self::To(_) | Self::Apart => Self::Apart,
        };
    }

    /// The agent and session a click opens, with none left out.
    pub fn take(&mut self) -> Option<(String, String)> {
        match std::mem::take(self) {
            Self::To(session) => session,
            Self::Nowhere | Self::Apart => None,
        }
    }
}

/// What a notice is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A turn ended with its reply.
    Finished,
    /// The agent waits for a yes or a no to a tool call.
    Approval,
    /// The agent asked the user something.
    Question,
    /// A turn ended in a problem.
    Failed,
    /// The account's usage limit stopped a turn.
    Limit,
}

impl Kind {
    /// Every kind, in the order the settings list them.
    pub const ALL: [Self; 5] = [Self::Finished, Self::Approval, Self::Question, Self::Failed, Self::Limit];

    /// What the config calls it (`Notifications::quiet`).
    pub fn key(self) -> &'static str {
        match self {
            Self::Finished => "finished",
            Self::Approval => "approval",
            Self::Question => "question",
            Self::Failed => "failed",
            Self::Limit => "limit",
        }
    }

    /// Its row in the settings: an icon, a title and a line about it.
    pub fn row(self) -> (char, &'static str, &'static str) {
        match self {
            Self::Finished => (icon::CHECK, "A reply is finished", "The agent is done and waits for you."),
            Self::Approval => (icon::SHIELD, "An agent asks for approval", "A tool call waits for your yes or no."),
            Self::Question => (icon::QUESTION, "An agent asks a question", "It cannot go on without your answer."),
            Self::Failed => (icon::ALERT, "A turn fails", "It stopped early with a problem."),
            Self::Limit => (icon::GAUGE, "A usage limit stops a session", "Its account ran out for now."),
        }
    }

    /// The notice's first line, about the agent called `agent`.
    fn headline(self, agent: &str) -> String {
        let did = match self {
            Self::Finished => "is done",
            Self::Approval => "asks for approval",
            Self::Question => "has a question",
            Self::Failed => "ran into a problem",
            Self::Limit => "is out of usage",
        };
        format!("{agent} {did}")
    }

    /// What a notice says when it may not quote the conversation, or has nothing to quote.
    fn plain(self) -> &'static str {
        match self {
            Self::Finished => "Its reply is ready.",
            Self::Approval => "A tool call waits for your yes or no.",
            Self::Question => "It waits for your answer.",
            Self::Failed => "The turn stopped early.",
            Self::Limit => "Its account's usage limit stopped the turn.",
        }
    }
}

/// When a notice is worth showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// While the app's window does not have the keyboard.
    Away,
    /// Only while the window is in the tray or minimised.
    Hidden,
    /// Always, unless the session it is about is the one on screen.
    Always,
}

/// How the app's window stands when something happens in `session`.
#[derive(Debug, Clone, Copy)]
pub struct Standing {
    /// It has the keyboard.
    pub focused: bool,
    /// It is in the tray or minimised.
    pub hidden: bool,
    /// The session is the open one.
    pub shows: bool,
}

impl When {
    /// The choices, the default first.
    pub const ALL: [Self; 3] = [Self::Away, Self::Hidden, Self::Always];

    /// What the config calls it.
    pub fn key(self) -> &'static str {
        match self {
            Self::Away => "away",
            Self::Hidden => "hidden",
            Self::Always => "always",
        }
    }

    /// The one saved as `key`; the default if none is.
    pub fn from_key(key: Option<&str>) -> Self {
        Self::ALL.into_iter().find(|when| Some(when.key()) == key).unwrap_or(Self::Away)
    }

    /// Its name in the settings.
    pub fn label(self) -> &'static str {
        match self {
            Self::Away => "While in another app",
            Self::Hidden => "While the window is hidden",
            Self::Always => "Always",
        }
    }

    /// A line on what it means.
    pub fn detail(self) -> &'static str {
        match self {
            Self::Away => "Whenever another app has the keyboard.",
            Self::Hidden if cfg!(windows) => "In the tray or minimised: never while it is on screen.",
            Self::Hidden => "Hidden or minimised: never while it is on screen.",
            Self::Always => "Also at AtroxaBot, for sessions not on screen.",
        }
    }

    /// Whether the user needs telling, with the window as it stands.
    pub fn tells(self, window: Standing) -> bool {
        match self {
            Self::Away => !window.focused,
            Self::Hidden => window.hidden,
            Self::Always => !(window.focused && window.shows && !window.hidden),
        }
    }
}

/// The turns too short for their end to be worth a notice: under how many
/// seconds, and what the settings call it.
pub const LENGTHS: [(u32, &str); 5] =
    [(0, "None"), (10, "Under 10 seconds"), (30, "Under 30 seconds"), (60, "Under 1 minute"), (300, "Under 5 minutes")];

/// What the settings call leaving out turns under `seconds`: one of
/// [`LENGTHS`], or the number itself where the config was written by hand.
pub fn length_label(seconds: u32) -> String {
    LENGTHS
        .iter()
        .find(|(length, _)| *length == seconds)
        .map_or_else(|| format!("Under {seconds} seconds"), |(_, label)| (*label).to_owned())
}

/// Most characters of a notice's title, and of each of its lines: what every
/// system shows without cutting it off itself.
const TITLE: usize = 60;
const LINE: usize = 180;

/// One message for the system to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// The agent and the session it is about: a click opens them. None for a test.
    pub session: Option<(String, String)>,
    /// Its first line: who, and what happened.
    pub title: String,
    /// The session's title, unless the settings keep what was said out of notices.
    pub about: String,
    /// What it says. Never empty: Windows shows nothing for an empty one.
    pub text: String,
}

impl Notice {
    /// A notice that `agent` (its id and its name) has `kind` to tell in
    /// `session` (its id and its title), in the words `said` unless the
    /// settings keep those out.
    pub fn new(
        kind: Kind,
        (agent, name): (&str, &str),
        (session, title): (&str, &str),
        said: &str,
        settings: &Notifications,
    ) -> Self {
        let (about, said) =
            if settings.hide_text { (String::new(), String::new()) } else { (brief(title, TITLE), brief(said, LINE)) };
        Self {
            session: Some((agent.to_owned(), session.to_owned())),
            title: brief(&kind.headline(name), TITLE),
            about,
            text: if said.is_empty() { kind.plain().to_owned() } else { said },
        }
    }

    /// What the settings' button sends, to show how a notice looks here.
    pub fn test() -> Self {
        Self {
            session: None,
            title: "AtroxaBot".to_owned(),
            about: String::new(),
            text: "This is how a notification from your agents looks.".to_owned(),
        }
    }

    /// What it says under its title, as one text: the session, then the words.
    #[cfg_attr(not(windows), allow(dead_code, reason = "macOS and Linux are handed the two apart"))]
    pub fn body(&self) -> String {
        if self.about.is_empty() { self.text.clone() } else { format!("{}\n{}", self.about, self.text) }
    }
}

/// `text` on one line of at most `most` characters, without what a system
/// would not print: line breaks become spaces, control characters go, and
/// Markdown's bold and code marks are dropped rather than shown.
fn brief(text: &str, most: usize) -> String {
    let mut words = text
        .split_whitespace()
        .map(|word| word.chars().filter(|c| !c.is_control() && !matches!(c, '*' | '`')).collect::<String>())
        .filter(|word| !word.is_empty());
    let mut line = String::new();
    let mut length = 0;
    for word in &mut words {
        let more = word.chars().count() + usize::from(length > 0);
        if length + more > most {
            // A word longer than the line is cut; any other is left out whole.
            if length == 0 {
                line.extend(word.chars().take(most - 1));
            }
            line.push('…');
            return line;
        }
        if length > 0 {
            line.push(' ');
        }
        line.push_str(&word);
        length += more;
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notice_is_shown_only_when_the_user_is_not_looking() {
        // A click leads to a session only while every notification that is out is about it.
        let about = |session: &str| Some(("scout".to_owned(), session.to_owned()));
        let mut leads = Leads::default();
        assert_eq!(leads.take(), None);
        leads.add(about("one"));
        leads.add(about("one"));
        assert_eq!(leads.take(), about("one"));
        assert_eq!(leads, Leads::Nowhere, "taken: the next click opens nothing of it");
        leads.add(about("one"));
        leads.add(about("two"));
        leads.add(about("two"));
        assert_eq!(leads, Leads::Apart, "which one was clicked is not told");
        assert_eq!(leads.take(), None);
        leads.add(None);
        assert_eq!((leads.take(), &leads), (None, &Leads::Nowhere), "a test leads to the window alone");

        let window = |focused, hidden, shows| Standing { focused, hidden, shows };
        // In another app: the default tells, whatever the session.
        assert!(When::Away.tells(window(false, false, true)));
        assert!(!When::Away.tells(window(true, false, false)));
        // Behind another window is not hidden.
        assert!(!When::Hidden.tells(window(false, false, true)));
        assert!(When::Hidden.tells(window(false, true, true)));
        // At the app, only what is not on screen.
        assert!(When::Always.tells(window(true, false, false)));
        assert!(!When::Always.tells(window(true, false, true)));
        assert!(When::Always.tells(window(false, false, true)));
        assert_eq!(When::from_key(None), When::Away);
        assert_eq!(When::from_key(Some("nonsense")), When::Away);
        for when in When::ALL {
            assert_eq!(When::from_key(Some(when.key())), when);
        }
    }

    #[test]
    fn a_notice_quotes_the_conversation_unless_told_not_to() {
        let mut settings = Notifications::default();
        let said = "Done: **three** files changed,\nand `cargo test` passes.";
        let notice = Notice::new(Kind::Finished, ("a1", "Coding"), ("s1", "Fix the build"), said, &settings);
        assert_eq!(notice.title, "Coding is done");
        assert_eq!(notice.body(), "Fix the build\nDone: three files changed, and cargo test passes.");
        assert_eq!(notice.session, Some(("a1".to_owned(), "s1".to_owned())));
        // Nothing to quote: it still says something, since Windows shows nothing for an empty text.
        let silent = Notice::new(Kind::Approval, ("a1", "Coding"), ("s1", ""), " \n ", &settings);
        assert_eq!(silent.body(), "A tool call waits for your yes or no.");
        settings.hide_text = true;
        let hidden = Notice::new(Kind::Failed, ("a1", "Coding"), ("s1", "Fix the build"), "secret words", &settings);
        assert_eq!(
            (hidden.title.as_str(), hidden.body().as_str()),
            ("Coding ran into a problem", "The turn stopped early.")
        );
    }

    #[test]
    fn what_a_notice_quotes_is_short_and_printable() {
        assert_eq!(brief("one two three", 9), "one two…");
        assert_eq!(brief("one two three", 13), "one two three");
        assert_eq!(brief("abcdefghij", 5), "abcd…");
        assert_eq!(brief("a\u{1b}[31mb\u{0}c\r\n\td", 40), "a[31mbc d");
        assert_eq!(brief("", 10), "");
        let long = "é".repeat(500);
        assert_eq!(brief(&long, 180).chars().count(), 180);
        // Every kind has a row and a key of its own.
        let keys: std::collections::HashSet<_> = Kind::ALL.into_iter().map(Kind::key).collect();
        assert_eq!(keys.len(), Kind::ALL.len());
        assert_eq!(length_label(60), "Under 1 minute");
        assert_eq!(length_label(45), "Under 45 seconds");
    }
}
