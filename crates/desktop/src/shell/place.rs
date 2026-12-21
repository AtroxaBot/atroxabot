//! Where the user types right now, and putting there what they say. Wherever that is in this app, their
//! dictation keys speak to it: the message box (`speech.rs` and the composer draw that), or any other text
//! box, which shows what it hears itself ([`crate::heard`]) and needs no button for it.
//!
//! * Words go to the box they were begun in, also when the user types elsewhere by the time they are
//!   written; when that box is gone, they are on the clipboard.
//! * A key, or an answer that hides what is typed, is never spoken: it would be kept with what was dictated,
//!   and read by whoever tidies it.

use atroxabot_core::speech;

use super::composer::insert_said;
use super::{Modal, Shell};
use crate::app::Action;
use crate::editor::Editor;

/// A text box of the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Line {
    /// The name of a provider, being changed.
    Rename,
    /// The address of a repository of skills.
    Address,
    /// What the skills of one are narrowed by.
    Filter,
    /// A field of what is being added.
    Field(usize),
}

/// A text box of this app, other than the message box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Place {
    /// What narrows an open list.
    Menu,
    /// This field of the agent's editor.
    Agent(usize),
    /// A box of the settings.
    Settings(Line),
    /// The search over everything.
    Spotlight,
    /// The title of this session.
    Title(String),
    /// What is looked for in this session.
    Find(String),
    /// The user's own answer to a question: which session asks, its request, and which of its questions.
    Answer { session: String, ask: String, step: usize },
}

/// Where what the user types goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Typing {
    /// Into the message for this owner.
    Message(String),
    /// Into another text box.
    Place(Place),
    /// Into a box that hides it.
    Hidden,
    /// Nowhere.
    Nowhere,
}

impl Shell {
    /// Where what the user types goes now, in the order [`Shell::key`] has it.
    pub(super) fn typing(&self) -> Typing {
        if self.menu.as_ref().is_some_and(|menu| menu.menu.typed()) {
            return Typing::Place(Place::Menu);
        }
        match &self.modal {
            Some(Modal::Agent(form)) => {
                return form.line().map_or(Typing::Nowhere, |index| Typing::Place(Place::Agent(index)));
            }
            Some(Modal::Settings(settings)) => return settings.typing(),
            Some(Modal::Spotlight(_)) => return Typing::Place(Place::Spotlight),
            Some(Modal::Stats(_) | Modal::Diff(_) | Modal::Picture(_) | Modal::Diagram(_)) => return Typing::Nowhere,
            None => {}
        }
        if self.renaming.is_some()
            && let Some(session) = &self.current
        {
            return Typing::Place(Place::Title(session.clone()));
        }
        if self.finding()
            && let Some(session) = &self.current
        {
            return Typing::Place(Place::Find(session.clone()));
        }
        if self.call.is_some() {
            return Typing::Nowhere;
        }
        if self.answering()
            && let Some(form) = &self.question
        {
            return if form.hides() {
                Typing::Hidden
            } else {
                Typing::Place(Place::Answer { session: form.session.clone(), ask: form.ask.clone(), step: form.step() })
            };
        }
        self.draft_owner().map_or(Typing::Nowhere, Typing::Message)
    }

    /// The text box at `place`, while it is there.
    pub(super) fn box_at(&mut self, place: &Place) -> Option<&mut Editor> {
        match (place, &mut self.modal) {
            (Place::Menu, _) => self.menu.as_mut().map(super::menu::MenuState::query),
            (Place::Agent(index), Some(Modal::Agent(form))) => Some(form.editor(*index)),
            (Place::Settings(line), Some(Modal::Settings(settings))) => settings.editor(*line),
            (Place::Spotlight, Some(Modal::Spotlight(spotlight))) => Some(spotlight.editor()),
            (Place::Title(session), _) if self.current.as_ref() == Some(session) => self.renaming.as_mut(),
            (Place::Find(session), _) => self.threads.get_mut(session)?.find.as_mut().map(|find| &mut find.editor),
            (Place::Answer { session, ask, step }, _) => {
                let form = self.question.as_mut().filter(|form| form.is_of(session, ask))?;
                form.own_answer(*step)
            }
            _ => None,
        }
    }

    /// Writes `text`, which the user said, at the caret of the box at `place`. Returns whether it is there.
    pub(super) fn say_into(&mut self, place: &Place, text: &str, actions: &mut Vec<Action>) -> bool {
        let how = self.config.speech.clone();
        let Some(editor) = self.box_at(place) else { return false };
        let before = editor.text().to_owned();
        insert_said(editor, &shaped(place, text), &how);
        match (place, &mut self.modal) {
            (Place::Spotlight, Some(Modal::Spotlight(spotlight))) => spotlight.changed(&before, actions),
            (Place::Menu, _) => {
                if let Some(menu) = &mut self.menu {
                    menu.narrowed();
                }
            }
            (Place::Answer { step, .. }, _) => {
                if let Some(form) = &mut self.question {
                    form.said(*step);
                }
            }
            _ => {}
        }
        true
    }
}

/// `text` as the box at `place` takes it: what is one line there stays one, and what is a name or is looked
/// for is no sentence, so the full stop a spoken one gets goes.
fn shaped(place: &Place, text: &str) -> String {
    if matches!(place, Place::Agent(super::agent_form::INSTRUCTIONS) | Place::Answer { .. }) {
        return text.to_owned();
    }
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let ends: &[char] = match place {
        Place::Menu | Place::Spotlight | Place::Find(_) => &['.', '?', '!', ',', '\u{2026}'],
        Place::Settings(_) | Place::Title(_) | Place::Agent(super::agent_form::NAME) => &['.'],
        Place::Agent(_) | Place::Answer { .. } => &[],
    };
    line.trim_end_matches(ends).to_owned()
}

/// What stands before the caret of `editor`, and `sure` and `guess` as they will stand after it: with the
/// space before the first word, and without its capital where a sentence goes on.
pub(super) fn standing(before: &str, sure: &str, guess: &str, how: &speech::Speech) -> (String, String) {
    let first = if sure.is_empty() { guess.trim_start() } else { sure };
    let first = speech::fitted(first, before, how);
    let lead = speech::after(before, &first);
    if sure.is_empty() {
        let guess = if first.is_empty() { String::new() } else { format!("{lead}{first}") };
        return (String::new(), guess);
    }
    (format!("{lead}{first}"), guess.to_owned())
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use atroxabot_core::{Ask, Session, Verdict};
    use atroxabot_voice::DictationEvent;
    use serde_json::json;

    use super::super::agent_form::{self, AgentForm};
    use super::super::menu::Menu;
    use super::super::question::TOOL;
    use super::super::settings::{self, Adding, Settings, Tab};
    use super::super::speech::tests::{asked, key, said, speaker};
    use super::super::spotlight::Spotlight;
    use super::super::thread::Thread;
    use super::*;
    use crate::elsewhere::Pressed;
    use crate::paint::Rect;
    use crate::pill::Mode;
    use crate::speech::{Speak, SpeechEvent};

    /// [`speaker`], with a session open.
    fn talker() -> (Shell, Instant) {
        let (mut shell, t) = speaker();
        let agent = shell.agent.clone().expect("an agent is chosen");
        let session = Session { id: "s".to_owned(), agent, title: "New session".to_owned(), ..Session::default() };
        shell.threads.insert("s".to_owned(), Thread::new(session));
        shell.current = Some("s".to_owned());
        shell.show_draft();
        (shell, t)
    }

    /// The user holds their keys from `ms` after `t` and says `words`. Returns what speaking is asked to do
    /// as the words are there.
    fn speak(shell: &mut Shell, (t, ms): (Instant, u64), words: &str) -> Vec<String> {
        assert_eq!(key(shell, Pressed::Down, (t, ms), true), ["start"], "the keys listen");
        assert!(shell.speaking_here() && !shell.dictating_elsewhere(), "in this window, not in another program");
        assert_eq!(key(shell, Pressed::Up, (t, ms + 900), true), ["stop"]);
        said(shell, words)
    }

    /// The agent of the open session asks these questions.
    fn asks(shell: &mut Shell, id: &str, questions: &serde_json::Value) {
        let ask = Ask {
            id: id.to_owned(),
            tool: TOOL.to_owned(),
            input: json!({ "questions": questions }).to_string(),
            ..Ask::default()
        };
        let session = shell.current.clone().expect("a session is open");
        let thread = shell.threads.get_mut(&session).expect("it is there");
        thread.asks.clear();
        thread.asks.push(ask.clone());
        assert!(shell.asks_question(&session, &ask));
    }

    /// The answers that go back, of the approvals `actions` settle.
    fn answers(actions: &[Action]) -> Vec<serde_json::Value> {
        let sent = actions.iter().filter_map(|action| match action {
            Action::Decide { verdict: Verdict::Answer(sent), .. } => serde_json::from_str(sent).ok(),
            _ => None,
        });
        sent.map(|sent: serde_json::Value| sent["answers"].clone()).collect()
    }

    /// The user's own answer to question `step`, as it stands on the card.
    fn own(shell: &mut Shell, step: usize) -> String {
        let form = shell.question.as_mut().expect("a question shows");
        form.own_answer(step).expect("it is asked").text().to_owned()
    }

    #[test]
    fn an_answer_is_spoken_into_the_card_that_asks() {
        let (mut shell, t) = talker();
        shell.composer.editor.insert("A draft");
        let asked_twice = json!([
            { "question": "Which?", "options": [{ "label": "One" }, { "label": "Two" }] },
            { "question": "And why?" },
        ]);
        asks(&mut shell, "q", &asked_twice);
        assert_eq!(speak(&mut shell, (t, 0), "Neither, start over."), [] as [&str; 0], "nothing is pasted");
        assert_eq!(own(&mut shell, 0), "Neither, start over.");
        assert_eq!(shell.composer.editor.text(), "A draft", "the message under the card is left as it was");

        // Enter while they speak: the answer goes, here on to the next question.
        let mut actions = Vec::new();
        key(&mut shell, Pressed::Down, (t, 5_000), true);
        assert!(shell.speaking_key(true, false, &mut actions));
        assert_eq!(asked(&actions), ["stop"]);
        said(&mut shell, "Really.");
        let form = shell.question.as_ref().expect("one is left");
        assert_eq!((form.step(), form.is_of(&form.session, "q")), (1, true));
        assert_eq!(own(&mut shell, 0), "Neither, start over. Really.");

        // Esc forgets what is said, and the card stays.
        key(&mut shell, Pressed::Down, (t, 9_000), true);
        assert!(shell.speaking_key(false, true, &mut actions));
        assert!(!shell.speaking_here() && shell.answering() && own(&mut shell, 1).is_empty());
        shell.ime_preedit("に".into(), None);
        assert!(shell.composer.preedit.is_none(), "what an input method is at goes to the answer");

        // The last one answered, all of it goes.
        key(&mut shell, Pressed::Down, (t, 12_000), true);
        shell.speaking_key(true, false, &mut actions);
        actions.clear();
        let event = SpeechEvent::Dictation(DictationEvent::Said("It is late.".into()));
        shell.speech_event(event, true, &mut actions);
        assert_eq!(answers(&actions), [json!({ "Which?": "Neither, start over. Really.", "And why?": "It is late." })]);
        assert!(shell.question.is_none());
    }

    #[test]
    fn an_answer_that_hides_what_is_typed_is_not_spoken() {
        let (mut shell, t) = talker();
        asks(&mut shell, "q", &json!([{ "question": "The token?", "secret": true }]));
        assert_eq!(key(&mut shell, Pressed::Down, (t, 0), true), [] as [&str; 0]);
        assert!(!shell.speaking_here() && !shell.dictating());
        let pill = shell.pill().expect("a press is never dropped without a word");
        assert_eq!((pill.mode, pill.hint.contains("not spoken")), (Mode::Problem, true));

        // Nor is an API key in the settings, nor the variables a server is given.
        for (tab, adding, field) in
            [(Tab::Providers, Adding::Provider(0), 2), (Tab::Integrations, Adding::Mcp(false), 3)]
        {
            let mut settings = Settings::new(tab);
            settings.add(adding);
            settings.fields.focus(field);
            shell.modal = Some(Modal::Settings(Box::new(settings)));
            assert_eq!(shell.typing(), Typing::Hidden);
        }
    }

    #[test]
    fn words_for_a_question_that_is_gone_are_on_the_clipboard() {
        let (mut shell, t) = talker();
        let one = json!([{ "question": "Which?", "options": [{ "label": "One" }] }]);
        asks(&mut shell, "q", &one);
        key(&mut shell, Pressed::Down, (t, 0), true);
        key(&mut shell, Pressed::Up, (t, 900), true);
        // Answered with the mouse meanwhile; another session's request of the same id is another question.
        asks(&mut shell, "q", &one);
        if let Some(form) = &mut shell.question {
            "another".clone_into(&mut form.session);
        }
        let mut actions = Vec::new();
        let event = SpeechEvent::Dictation(DictationEvent::Said("The second.".into()));
        shell.speech_event(event, true, &mut actions);
        let copied = |action: &Action| {
            matches!(action, Action::Speech(Speak::Paste { text, paste: false, .. })
                if text == "The second.")
        };
        assert!(actions.iter().any(copied), "they are not lost");
        assert_eq!(own(&mut shell, 0), "");
        assert_eq!(shell.composer.editor.text(), "");
    }

    #[test]
    fn an_agent_is_described_by_speaking() {
        let (mut shell, t) = talker();
        let mut form = AgentForm::new(None);
        form.editor(agent_form::NAME).set("");
        shell.modal = Some(Modal::Agent(Box::new(form)));
        let field = |shell: &mut Shell, index: usize| {
            shell.box_at(&Place::Agent(index)).expect("the editor is open").text().to_owned()
        };
        let focus = |shell: &mut Shell, index: usize| {
            if let Some(Modal::Agent(form)) = &mut shell.modal {
                form.type_in(index);
            }
        };
        focus(&mut shell, agent_form::NAME);
        speak(&mut shell, (t, 0), "Scout.");
        assert_eq!(field(&mut shell, agent_form::NAME), "Scout", "a name is no sentence");
        focus(&mut shell, agent_form::INSTRUCTIONS);
        speak(&mut shell, (t, 5_000), "You review code.\nBe brief.");
        speak(&mut shell, (t, 10_000), "Name the file.");
        assert_eq!(field(&mut shell, agent_form::INSTRUCTIONS), "You review code.\nBe brief. Name the file.");
        // What is marked is written over, as by a key.
        shell.box_at(&Place::Agent(agent_form::INSTRUCTIONS)).expect("open").select_all();
        speak(&mut shell, (t, 15_000), "You write tests.");
        assert_eq!(field(&mut shell, agent_form::INSTRUCTIONS), "You write tests.");

        // They type in another field meanwhile: that ends it, and the words go where they were begun.
        key(&mut shell, Pressed::Down, (t, 20_000), true);
        focus(&mut shell, agent_form::NAME);
        let mut actions = Vec::new();
        shell.follow_speaker(&mut actions);
        assert_eq!(asked(&actions), ["stop"]);
        said(&mut shell, "Run them too.");
        assert_eq!(field(&mut shell, agent_form::NAME), "Scout");
        assert_eq!(field(&mut shell, agent_form::INSTRUCTIONS), "You write tests. Run them too.");
        assert_eq!(shell.composer.editor.text(), "", "none of it went to the message box");
    }

    #[test]
    fn every_other_text_box_takes_what_is_said() {
        let (mut shell, t) = talker();
        // The session's title: what it was is marked as it opens, and Enter keeps the new one.
        let session = shell.current.clone().expect("a session is open");
        if let Some(thread) = shell.threads.get_mut(&session) {
            thread.loaded = true;
        }
        let mut title = Editor::default();
        title.insert("New session");
        title.select_all();
        shell.renaming = Some(title);
        key(&mut shell, Pressed::Down, (t, 0), true);
        assert!(shell.speaking_key(true, false, &mut Vec::new()));
        said(&mut shell, "The parser's escapes.");
        assert!(shell.renaming.is_none());
        assert_eq!(shell.threads[&session].session.title, "The parser's escapes");

        // What is looked for in the session.
        if let Some(thread) = shell.threads.get_mut(&session) {
            thread.open_find("", true, false);
        }
        speak(&mut shell, (t, 5_000), "Escapes.");
        let find = |shell: &mut Shell| shell.box_at(&Place::Find(session.clone())).map(|line| line.text().to_owned());
        assert_eq!(find(&mut shell).as_deref(), Some("Escapes"));

        // Everywhere.
        shell.modal = Some(Modal::Spotlight(Box::<Spotlight>::default()));
        speak(&mut shell, (t, 10_000), "Parser?");
        assert_eq!(shell.box_at(&Place::Spotlight).expect("open").text(), "Parser");

        // A field of the settings, and with none on the page there is nowhere to type: it is copied.
        let mut page = Settings::new(Tab::Dictation);
        page.add(Adding::Word);
        shell.modal = Some(Modal::Settings(Box::new(page)));
        speak(&mut shell, (t, 15_000), "Wispr Flow.");
        let name = Place::Settings(Line::Field(settings::NAME));
        assert_eq!(shell.box_at(&name).expect("open").text(), "Wispr Flow");
        shell.modal = Some(Modal::Settings(Box::new(Settings::new(Tab::General))));
        assert_eq!(key(&mut shell, Pressed::Down, (t, 20_000), true), ["start"]);
        assert!(shell.dictating_elsewhere() && shell.pill().is_some(), "the pill shows that it listens");
        key(&mut shell, Pressed::Up, (t, 21_000), true);
        assert_eq!(said(&mut shell, "Hello"), ["paste Hello"]);
        shell.modal = None;

        // What narrows the models, over everything else.
        shell.open_menu(Menu::Model, Rect::new(0.0, 0.0, 100.0, 30.0));
        speak(&mut shell, (t, 25_000), "Opus.");
        assert_eq!(shell.box_at(&Place::Menu).expect("open").text(), "Opus");
    }

    #[test]
    fn the_last_words_again_go_into_the_box_and_not_through_the_clipboard() {
        let (mut shell, t) = talker();
        speak(&mut shell, (t, 0), "Start over.");
        asks(&mut shell, "q", &json!([{ "question": "And now?" }]));
        assert_eq!(key(&mut shell, Pressed::Again, (t, 5_000), true), [] as [&str; 0]);
        assert_eq!(own(&mut shell, 0), "Start over.");
        assert_eq!(key(&mut shell, Pressed::Again, (t, 6_000), false), ["paste Start over."], "elsewhere, pasted");
    }

    #[test]
    fn a_box_shows_what_it_hears_while_it_hears_it() {
        let (mut shell, t) = talker();
        asks(&mut shell, "q", &json!([{ "question": "And now?" }]));
        speak(&mut shell, (t, 0), "Start over");
        key(&mut shell, Pressed::Down, (t, 5_000), true);
        let partial = DictationEvent::Partial { sure: "And then".into(), guess: " stop".into() };
        shell.speech_event(SpeechEvent::Dictation(partial), true, &mut Vec::new());
        let ui = crate::ui::Ui::default();
        shell.show_heard(&ui, &mut Vec::new());
        let line = shell.question.as_mut().and_then(|form| form.own_answer(0)).expect("it is asked");
        assert_eq!(line.shown(), "Start over and then stop");
        assert_eq!((line.shown_caret(), line.text()), (line.shown().len(), "Start over"));
        assert!(shell.pill().is_none(), "the box shows it, not the bar over the screen");
        // Forgotten, nothing of it is left there.
        shell.speaking_key(false, true, &mut Vec::new());
        shell.show_heard(&ui, &mut Vec::new());
        let line = shell.question.as_mut().and_then(|form| form.own_answer(0)).expect("it is asked");
        assert!(line.heard.is_none() && line.shown() == "Start over");
    }
}
