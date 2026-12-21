//! The scenes for `snapshot.rs` of the user speaking to a text box that is not the message box: their own
//! answer to a question, an agent's instructions, a word for the settings, and the lines that search.

use atroxabot_core::Ask;
use serde_json::json;

use super::agent_form::{self, AgentForm};
use super::menu::Menu;
use super::question::TOOL;
use super::settings::{Adding, Settings, Tab};
use super::snapshot::shell;
use super::{Modal, Shell};
use crate::editor::Editor;
use crate::paint::Rect;

/// `shell` as the user speaks to the box that has the keyboard: the words that stand and the ones that may
/// still change, while it listens (`phase` 0) or writes them down (1).
fn hears(mut shell: Shell, heard: (&str, &str), phase: u8) -> Shell {
    shell.speak_for_a_picture(heard, phase);
    shell
}

/// The agent asks something with two answers to pick from.
fn asking() -> Shell {
    let mut shell = shell();
    let input = json!({ "questions": [
        { "question": "How many spaces should a tab in the source count as?", "header": "Tabs",
          "options": [
            { "label": "Four", "description": "As the editor shows them." },
            { "label": "Eight", "description": "As a terminal does." } ] },
    ]});
    if let Some(thread) = shell.thread_mut() {
        let ask = Ask { id: "q".into(), tool: TOOL.into(), input: input.to_string(), ..Ask::default() };
        thread.busy = true;
        thread.asks.push(ask);
    }
    shell
}

fn described() -> Shell {
    let mut shell = shell();
    let mut form = AgentForm::new(shell.selected_agent());
    form.type_in(agent_form::INSTRUCTIONS);
    shell.modal = Some(Modal::Agent(Box::new(form)));
    shell
}

fn worded() -> Shell {
    let mut shell = shell();
    "parakeet-unified-en".clone_into(&mut shell.config.speech.model);
    shell.speech.find(vec!["parakeet-unified-en"], Vec::new());
    let mut page = Settings::new(Tab::Dictation);
    page.add(Adding::Word);
    page.scroll.shift(1040.0);
    shell.modal = Some(Modal::Settings(Box::new(page)));
    shell
}

fn searched() -> Shell {
    let mut shell = shell();
    shell.modal = Some(Modal::Spotlight(Box::default()));
    shell
}

fn narrowed() -> Shell {
    let mut shell = shell();
    shell.open_menu(Menu::Model, Rect::new(905.0, 760.0, 240.0, 30.0));
    shell
}

fn retitled() -> Shell {
    let mut shell = shell();
    let mut title = Editor::default();
    title.insert("Fix the parser");
    title.select_all();
    shell.renaming = Some(title);
    shell
}

fn found() -> Shell {
    let mut shell = shell();
    if let Some(thread) = shell.thread_mut() {
        thread.open_find("", true, false);
    }
    shell
}

/// Every scene, by name.
pub(super) fn scenes() -> Vec<(&'static str, Shell)> {
    let long = "Two, as the style guide says, and warn about a file that mixes them, with the line where";
    let taller = format!(
        "{long} it begins and the one where it ends. Then read the whole folder once more, since the \
                          generated files were left out the first time, and tell me which of them would change. If \
                          that is more than a handful, leave them as they are and write down why. The editor's own \
                          settings can stay out of it, as they are not in the repository, and so can the vendored \
                          code under third_party, which nobody here wrote and which we never format."
    );
    let instructions = "Before you change a file, say in one line what";
    vec![
        ("speaking-answer", hears(asking(), ("Two, as the style", " guide says"), 0)),
        ("speaking-answer-nothing-yet", hears(asking(), ("", ""), 0)),
        ("speaking-answer-long", hears(asking(), (long, " it begins"), 0)),
        ("speaking-answer-tall", hears(asking(), (&taller, " So"), 0)),
        ("answer-tall", {
            let mut shell = asking();
            if let Some((session, ask)) = shell.facing_ask()
                && shell.asks_question(&session, &ask)
                && let Some(form) = &mut shell.question
            {
                form.insert(&format!("{long} it begins.\n\nThen read the folder once more."));
            }
            shell
        }),
        ("speaking-answer-writing", hears(asking(), ("Two, as the style guide says.", ""), 1)),
        ("speaking-instructions", hears(described(), (instructions, " you are going to do"), 0)),
        ("speaking-word", hears(worded(), ("", "Wispr Flow"), 0)),
        ("speaking-search", hears(searched(), ("", "The parser"), 0)),
        ("speaking-model", hears(narrowed(), ("", "Opus"), 0)),
        ("speaking-title", hears(retitled(), ("Escapes in the", " parser"), 0)),
        ("speaking-find", hears(found(), ("", "escape"), 0)),
    ]
}
