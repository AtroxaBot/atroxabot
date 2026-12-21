//! What a lead's sessions think with: the models it may choose from ([`Shell::models_told`]), which one it
//! means by the name it or the user gave ([`Shell::wished`]), and having a session think with it.
//!
//! * A name is looked for on what the session has now first, then on the user's other accounts, then on their
//!   APIs. It is never guessed at: one that fits several models is answered with which.
//! * A provider that wants a person behind every message is no choice here, as no lead steers a session there.
//! * One that is paid by use, where the lead's own is not, costs the user money they did not think of: a
//!   session begins there only on their yes ([`Shell::is_paid_apart`]), and none is moved there.

use std::fmt::Write as _;

use atroxabot_core::lead::{RUNS_ON, Wish};
use atroxabot_core::{Agent, Connection, ConnectionKind, SessionSummary, unix_now};

use super::menu::ModelChoice;
use super::{Shell, until};
use crate::app::Action;

/// Most models named of one provider: an API may list hundreds.
const MODELS_NAMED: usize = 16;
/// How much of what is said of a model goes along, in characters.
const ABOUT: usize = 90;

/// `name` as names are compared: its letters and digits, small.
fn bare(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The words `name` is made of, small: `gpt-5.5 Codex` is `gpt`, `5`, `5`, `codex`.
fn parts(name: &str) -> Vec<String> {
    name.split(|c: char| !c.is_alphanumeric()).filter(|part| !part.is_empty()).map(str::to_lowercase).collect()
}

/// Whether `asked` are among the words of `name`, side by side and in their order.
fn within(asked: &[String], name: &str) -> bool {
    !asked.is_empty() && parts(name).windows(asked.len()).any(|words| words == asked)
}

/// The models of `offered` that `name` is, or may be: one it names in full, else those whose name holds it, the
/// earlier versions only where no current one does.
fn fitting<'a>(offered: &'a [ModelChoice], name: &str) -> Vec<&'a ModelChoice> {
    fn names(choice: &ModelChoice) -> [&str; 3] {
        [&choice.value, &choice.full, &choice.label]
    }
    let asked = bare(name);
    if asked.is_empty() {
        return Vec::new();
    }
    if let Some(exact) = offered.iter().find(|choice| names(choice).into_iter().any(|name| bare(name) == asked)) {
        return vec![exact];
    }
    let asked = parts(name);
    let fits = |choice: &&ModelChoice| names(choice).into_iter().any(|name| within(&asked, name));
    let (earlier, current): (Vec<_>, Vec<_>) = offered.iter().filter(fits).partition(|choice| choice.earlier);
    if current.is_empty() { earlier } else { current }
}

/// The level of `levels` that is meant by `asked`.
fn level(levels: &[String], asked: &str) -> Option<String> {
    let asked = bare(asked);
    let meant = match asked.as_str() {
        "extra" | "extrahigh" | "veryhigh" => "xhigh",
        "maximum" | "highest" => "max",
        "med" | "normal" => "medium",
        "minimum" => "minimal",
        other => other,
    };
    levels.iter().find(|level| bare(level) == meant).cloned()
}

/// `text` up to `most` characters.
fn short(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

impl Shell {
    /// The providers a session of a lead's may think through: the one `agent` has first, then the user's
    /// accounts, then their APIs.
    fn lead_providers(&self, agent: &Agent) -> Vec<Connection> {
        let mut all = self.config.all_connections();
        all.retain(|connection| !connection.kind.is_hands_on());
        all.sort_by_key(|connection| (connection.id != agent.connection, !connection.kind.is_account()));
        all
    }

    /// Asks for the lists of the providers a lead may choose from that are not known yet, so that they are
    /// there when it does.
    pub(super) fn want_lead_models(&mut self, actions: &mut Vec<Action>) {
        for connection in self.config.all_connections() {
            if !connection.kind.is_hands_on() {
                self.want_models(&connection, actions);
            }
        }
    }

    /// Whether `to` is paid by use where the provider of `agent` is not.
    pub(super) fn is_paid_apart(&self, agent: &Agent, to: &str) -> bool {
        let paid = |id: &str| self.config.connection(id).is_some_and(|connection| !connection.kind.is_account());
        to != agent.connection && paid(to) && !paid(&agent.connection)
    }

    /// `agent` thinking with what the lead wishes for.
    ///
    /// # Errors
    /// There is no such provider, model or effort, or it is not clear which; with what there is.
    pub(super) fn wished(&self, agent: &Agent, wish: &Wish) -> Result<Agent, String> {
        let mut providers = self.lead_providers(agent);
        if !wish.provider.is_empty() {
            let asked = parts(&wish.provider);
            let exact = |connection: &Connection| {
                connection.id == wish.provider || bare(&connection.name) == bare(&wish.provider)
            };
            let one = providers.iter().position(exact);
            providers = match one {
                Some(one) => vec![providers.swap_remove(one)],
                None => providers.into_iter().filter(|connection| within(&asked, &connection.name)).collect(),
            };
            if providers.is_empty() {
                let names: Vec<String> = self.lead_providers(agent).into_iter().map(|one| one.name).collect();
                return Err(format!(
                    "there is no provider `{}` to use here. There is: {}",
                    wish.provider,
                    names.join(", ")
                ));
            }
        }
        let mut agent = if wish.model.is_empty() {
            match providers.first().filter(|_| !wish.provider.is_empty()) {
                Some(to) if to.id != agent.connection => self.moved(agent.clone(), &to.id),
                _ => agent.clone(),
            }
        } else {
            let (to, model) = self.named(agent, &providers, &wish.model)?;
            let mut agent = if to.id == agent.connection { agent.clone() } else { self.moved(agent.clone(), &to.id) };
            // The provider's default is not pinned, as where the user picks it.
            let is_default = self.offered(&to).first().is_some_and(|first| first.value == model);
            agent.model = if is_default { String::new() } else { model };
            agent
        };
        let Some(connection) = self.connection(&agent) else { return Err("its provider is gone".to_owned()) };
        if let Some(why) = self.held_up(&agent) {
            return Err(format!(
                "{} cannot be used now, which only the user can mend. They would read: {why}",
                connection.name
            ));
        }
        if !wish.effort.is_empty() {
            let model = self.model_in_use(&connection, &agent.model);
            let levels = Self::effort_choices(connection.kind, &model);
            agent.effort = level(&levels, &wish.effort).ok_or_else(|| match levels.as_slice() {
                [] => format!("{} has no effort to choose: leave `effort` out", model.label),
                _ => format!("{} does not think at `{}`. It takes: {}", model.label, wish.effort, levels.join(", ")),
            })?;
        }
        Ok(agent)
    }

    /// The model called `name` on the first of `providers` that has it, by the value it is chosen with.
    fn named(&self, agent: &Agent, providers: &[Connection], name: &str) -> Result<(Connection, String), String> {
        let mut unsure = None;
        for connection in providers {
            let offered = self.offered(connection);
            // An API that lists nothing takes what it is given, when it is named.
            if offered.is_empty() && providers.len() == 1 && connection.kind == ConnectionKind::OpenAi {
                return Ok((connection.clone(), name.to_owned()));
            }
            let there = Agent { connection: connection.id.clone(), model: name.to_owned(), ..agent.clone() };
            match fitting(&offered, name).as_slice() {
                [] => {}
                // One that cannot be used is taken only when it is the only one there is.
                [one] => match self.held_up(&there).filter(|_| providers.len() > 1) {
                    Some(why) => _ = unsure.get_or_insert(why),
                    None => return Ok((connection.clone(), one.value.clone())),
                },
                several => {
                    let names: Vec<&str> = several.iter().take(MODELS_NAMED).map(|one| one.label.as_str()).collect();
                    let which = format!("`{name}` may be several on {}: {}", connection.name, names.join(", "));
                    unsure.get_or_insert(which);
                }
            }
        }
        Err(unsure.unwrap_or_else(|| {
            let names = |connection: &Connection| {
                let offered = self.offered(connection);
                let names: Vec<&str> = offered.iter().take(MODELS_NAMED).map(|one| one.label.as_str()).collect();
                (!names.is_empty()).then(|| format!("\n- {}: {}", connection.name, names.join(", ")))
            };
            format!("there is no model `{name}`. There is:{}", providers.iter().filter_map(names).collect::<String>())
        }))
    }

    /// What a lead is told of what a session of its thinks with: that, and whether it is out of usage.
    pub(super) fn runs_on_told(&self, agent: &Agent) -> String {
        let out = match self.out_until(&agent.connection, agent) {
            None => "",
            Some(0) => "\ncareful: that is out of usage, so it may have to wait",
            Some(at) => {
                &format!("\ncareful: that is out of usage, back {}: it may have to wait", until(unix_now(), at))
            }
        };
        format!("{RUNS_ON}{}{out}", self.thinks_told(agent))
    }

    /// What `agent` thinks with, in words: `Claude, Opus 5.5 · High`.
    fn thinks_told(&self, agent: &Agent) -> String {
        let Some(connection) = self.connection(agent) else { return String::new() };
        format!("{}, {}", connection.name, self.thinks_with(&connection, agent))
    }

    /// What `list_models` answers the lead whose own choice `agent` has.
    pub(super) fn models_told(&self, agent: &Agent) -> String {
        let mut out =
            format!("A session thinks with what you do ({}) unless you name something else.", self.thinks_told(agent));
        for connection in self.lead_providers(agent) {
            let own = connection.id == agent.connection;
            let mut said =
                vec![if connection.kind.is_account() { "an account of the user's" } else { "paid by use" }.to_owned()];
            if own {
                said.insert(0, "yours".to_owned());
            }
            let there = if own { agent.clone() } else { self.moved(agent.clone(), &connection.id) };
            match self.out_until(&connection.id, &there) {
                Some(0) => said.push("out of usage".to_owned()),
                Some(at) => said.push(format!("out of usage, back {}", until(unix_now(), at))),
                None => {}
            }
            let _ = write!(out, "\n\n# {} ({})", connection.name, said.join(", "));
            let offered = self.offered(&connection);
            // A model has to be picked where none is by itself: that is not in the way of choosing here.
            if let Some(why) = self.held_up(&there).filter(|_| connection.kind.is_account()) {
                let _ = write!(out, "\nNot ready: {why}");
                continue;
            }
            if offered.is_empty() {
                out.push_str("\nIts models are not known (yet). A name the user gave can be tried with `provider`.");
            }
            for (at, model) in offered.iter().take(MODELS_NAMED).enumerate() {
                let _ = write!(out, "\n- {}", model.label);
                if at == 0 && connection.kind.is_account() {
                    out.push_str(" (its default)");
                }
                let levels = Self::effort_choices(connection.kind, model);
                if !levels.is_empty() {
                    let _ = write!(out, " [{}]", levels.join(", "));
                }
                if !model.detail.is_empty() {
                    let _ = write!(out, ": {}", short(&model.detail, ABOUT));
                }
            }
            if offered.len() > MODELS_NAMED {
                let _ = write!(out, "\n- and {} more, by their names", offered.len() - MODELS_NAMED);
            }
        }
        out
    }

    /// The agent of the session `known` as it thinks with it, also where its messages are not in memory.
    pub(super) fn thinker(&self, known: &SessionSummary) -> Option<Agent> {
        let read = self.threads.get(&known.id).is_some_and(|thread| thread.loaded);
        read.then(|| self.agent_of(&known.id)).flatten().or_else(|| {
            let mut agent = self.agents.iter().find(|agent| agent.id == known.agent)?.clone();
            if self.config.connection(&known.provider).is_some() {
                agent.connection.clone_from(&known.provider);
                agent.model.clone_from(&known.model);
                agent.effort.clone_from(&known.effort);
            }
            Some(agent)
        })
    }

    /// The lead `lead` has `session`, which it steers, think with what it wishes for from its next turn on.
    pub(super) fn model_set(
        &mut self,
        lead: &str,
        session: &str,
        wish: &Wish,
        actions: &mut Vec<Action>,
    ) -> Result<String, String> {
        let now = self.thinker(self.mine(lead, session)?).ok_or("the agent is gone")?;
        let next = self.wished(&now, wish)?;
        if self.is_paid_apart(&now, &next.connection) {
            return Err(
                "that provider is paid by use, so only the user moves a session there: they pick it at the top of that \
                 session, or say yes to a new one you start on it"
                    .to_owned(),
            );
        }
        let told = self.runs_on_told(&next);
        let moves = next.connection != now.connection;
        let held = moves && self.threads.get(session).is_some_and(|thread| thread.resume.is_some());
        if held {
            self.cancel_resume(session);
        }
        if let Some(connection) = self.connection(&next) {
            self.want_models(&connection, actions);
        }
        self.remember(session, actions);
        let thread = self.threads.get_mut(session).ok_or("that session is gone")?;
        let busy = thread.busy;
        if thread.loaded {
            self.think_with(session, &next, actions);
        } else {
            // Its messages come first: nothing is saved over them.
            if let Some(known) = self.sessions.iter_mut().find(|known| known.id == session) {
                (known.provider, known.model, known.effort) =
                    (next.connection.clone(), next.model.clone(), next.effort.clone());
            }
            thread.desk.choice = Some(Box::new(next));
        }
        let when = match (busy, held) {
            (true, _) => "From its next turn on; the one that runs goes on as it was.",
            (_, true) => "From now on. A usage limit had stopped it: write to it to have it go on.",
            _ => "From its next turn on.",
        };
        Ok(format!("{}: {when}\n{told}", self.called(session)))
    }

    /// Makes the provider, model and effort of `agent` those of `session`, whose messages are in memory. Its
    /// agent's own stay as they are: it is the lead that chose, for this one.
    pub(super) fn think_with(&mut self, session: &str, agent: &Agent, actions: &mut Vec<Action>) {
        let moved = self.agent_of(session).is_none_or(|was| was.connection != agent.connection);
        let Some(thread) = self.threads.get_mut(session).filter(|thread| thread.loaded) else { return };
        thread.session.keep_choice(agent);
        actions.push(Action::SaveSession(Box::new(thread.session.clone())));
        if moved {
            self.close_idle(session, actions);
        }
        self.touch_summary(session);
    }
}

#[cfg(test)]
mod tests {
    use atroxabot_core::{ClaudeInfo, ClaudeModel, CodexAccount, CodexInfo, CodexModel, Model, Session, lead};
    use serde_json::{Value, json};

    use super::super::lead::tests::{at_work, calls, id_in};
    use super::*;

    fn offered() -> Vec<ModelChoice> {
        let one = |value: &str, full: &str, label: &str, earlier| ModelChoice {
            value: value.into(),
            full: full.into(),
            label: label.into(),
            earlier,
            ..ModelChoice::default()
        };
        vec![
            one("default", "claude-opus-5-5", "Opus 5.5", false),
            one("sonnet", "claude-sonnet-5", "Sonnet 5", false),
            one("claude-opus-5-1", "claude-opus-5-1", "Opus 5.1", true),
            one("gpt-5.5", "", "GPT-5.5", false),
            one("gpt-5.5-codex", "", "GPT-5.5 Codex", false),
            one("gpt-5.5-mini", "", "GPT-5.5 Mini", false),
        ]
    }

    #[test]
    fn a_model_is_found_by_what_people_call_it() {
        let offered = offered();
        let found = |name: &str| -> Vec<String> {
            fitting(&offered, name).into_iter().map(|choice| choice.label.clone()).collect()
        };
        assert_eq!(found("opus"), ["Opus 5.5"], "the current one");
        assert_eq!(found("Opus 5.1"), ["Opus 5.1"], "an earlier one by its name");
        assert_eq!(found("claude-sonnet-5"), ["Sonnet 5"]);
        assert_eq!(found("gpt 5.5"), ["GPT-5.5"], "the one that is called so, not one that begins so");
        assert_eq!(found("codex"), ["GPT-5.5 Codex"]);
        assert_eq!(found("gpt").len(), 3, "which is not guessed");
        assert!(found("us").is_empty() && found("").is_empty() && found("5.55").is_empty(), "no part of a word");
    }

    #[test]
    fn a_level_is_found_by_what_people_call_it() {
        let levels = ["low", "medium", "high", "xhigh"].map(str::to_owned);
        assert_eq!(level(&levels, "Extra high").as_deref(), Some("xhigh"));
        assert_eq!(level(&levels, " HIGH ").as_deref(), Some("high"));
        assert_eq!(level(&levels, "max"), None, "never another than was asked for");
        assert_eq!(level(&[], "high"), None);
    }

    /// A lead at work with a session of its own, whose user has two providers beside Claude: Codex, and one paid
    /// by use.
    fn with_choice() -> (Shell, String, String) {
        let (mut shell, lead, worker) = at_work();
        let mut info = ClaudeInfo::default();
        info.account.email = "me@example.com".into();
        let model = |value: &str, resolved: &str, efforts: &[&str]| ClaudeModel {
            value: value.into(),
            resolved: resolved.into(),
            efforts: efforts.iter().map(|level| (*level).to_owned()).collect(),
            ..ClaudeModel::default()
        };
        info.models = vec![
            model("default", "claude-opus-5-5", &["low", "medium", "high", "xhigh"]),
            model("sonnet", "claude-sonnet-5", &["low", "medium", "high"]),
            model("haiku", "claude-haiku-4-5", &[]),
        ];
        shell.claude_info(Connection::CLAUDE_AGENT, Ok(info));
        shell.config.connections.push(Connection { id: "codex".into(), ..Connection::codex("Codex") });
        let codex = CodexInfo {
            account: Some(CodexAccount::default()),
            models: vec![CodexModel {
                id: "gpt-5.5-codex".into(),
                name: "GPT-5.5 Codex".into(),
                efforts: vec!["low".into(), "high".into()],
                default_effort: "low".into(),
                is_default: true,
                ..CodexModel::default()
            }],
            ..CodexInfo::default()
        };
        shell.codex_info("codex", Ok(codex), &mut Vec::new());
        let paid = Connection { kind: ConnectionKind::OpenAi, name: "Router".into(), ..Connection::default() };
        shell.config.connections.push(Connection { id: "router".into(), ..paid });
        let listed = Model { id: "z/glm-6".into(), name: "GLM 6".into(), ..Model::default() };
        shell.models_loaded("router", Ok(vec![listed]));
        (shell, lead, worker)
    }

    fn thinks(shell: &Shell, session: &str) -> (String, String, String) {
        let own = &shell.threads[session].session;
        (own.provider.clone(), own.model.clone(), own.effort.clone())
    }

    fn of(provider: &str, model: &str, effort: &str) -> (String, String, String) {
        (provider.into(), model.into(), effort.into())
    }

    #[test]
    fn a_session_starts_on_what_the_user_named() {
        let (mut shell, lead, _) = with_choice();
        let start = |shell: &mut Shell, model: &str, effort: &str, provider: &str| {
            let input = json!({ "title": "Docs", "brief": "Write them", "model": model, "effort": effort, "provider": provider });
            calls(shell, &lead, lead::START, &input).0
        };
        let said = start(&mut shell, "Sonnet", "High", "").expect("started");
        assert!(said.contains("runs on: Claude, Sonnet 5 · High"), "{said}");
        assert_eq!(thinks(&shell, &id_in(&said)), of(Connection::CLAUDE_AGENT, "sonnet", "high"));
        // The model's own provider is found where only one has it; the default is not pinned.
        let said = start(&mut shell, "codex", "", "").expect("started");
        assert_eq!(thinks(&shell, &id_in(&said)).0, "codex");
        assert!(said.contains("runs on: Codex, GPT-5.5 Codex"), "{said}");
        let said = start(&mut shell, "opus", "extra high", "").expect("started");
        assert_eq!(thinks(&shell, &id_in(&said)), of(Connection::CLAUDE_AGENT, "", "xhigh"));
        // What there is not is said, with what there is, and nothing starts on something else.
        let before = shell.sessions.len();
        let why = start(&mut shell, "sonnet", "xhigh", "").expect_err("no such level");
        assert!(why.contains("low, medium, high"), "{why}");
        let why = start(&mut shell, "haiku", "high", "").expect_err("no level at all");
        assert!(why.contains("no effort"), "{why}");
        let why = start(&mut shell, "llama", "", "").expect_err("no such model");
        assert!(why.contains("Sonnet 5") && why.contains("GPT-5.5 Codex") && why.contains("GLM 6"), "{why}");
        let why = start(&mut shell, "", "", "Mistral").expect_err("no such provider");
        assert!(why.contains("Codex") && why.contains("Router"), "{why}");
        assert_eq!(shell.sessions.len(), before);
        assert!(shell.facing().is_none(), "it may start sessions without asking");
        // What costs the user money they did not think of, they see first.
        let said = start(&mut shell, "glm", "", "").expect("asked");
        assert!(said.contains("go-ahead") && shell.facing_lead(), "{said}");
        // A model there is, on a provider that is signed out, is not said to be missing.
        if let Some(super::super::CodexAccount::Ready(info)) = shell.codex.get_mut("codex") {
            (info.account, info.requires_auth) = (None, true);
        }
        let why = start(&mut shell, "codex", "", "").expect_err("nobody is signed in");
        assert!(why.contains("not signed in"), "{why}");
    }

    #[test]
    fn a_session_is_moved_to_another_model_as_the_user_says() {
        let (mut shell, lead, worker) = with_choice();
        let set = |shell: &mut Shell, session: &str, more: &Value| {
            let mut input = more.clone();
            input["session"] = session.into();
            calls(shell, &lead, lead::MODEL, &input)
        };
        let (said, actions) = set(&mut shell, &worker, &json!({ "model": "sonnet", "effort": "low" }));
        assert!(said.is_ok_and(|said| said.contains("the one that runs goes on") && said.contains("Sonnet 5 · Low")));
        assert_eq!(thinks(&shell, &worker), of(Connection::CLAUDE_AGENT, "sonnet", "low"));
        assert!(actions.iter().any(|action| matches!(action, Action::SaveSession(_))));
        assert_eq!(thinks(&shell, &lead).1, "", "the lead's own stays");
        // Only the effort: the model stays.
        set(&mut shell, &worker, &json!({ "effort": "high" })).0.expect("set");
        assert_eq!(thinks(&shell, &worker), of(Connection::CLAUDE_AGENT, "sonnet", "high"));
        assert!(set(&mut shell, &worker, &json!({})).0.is_err(), "nothing named");
        assert!(set(&mut shell, &worker, &json!({ "provider": "Router" })).0.is_err_and(|why| why.contains("paid")));
        // One of the user's is not changed under them, until they hand it over.
        assert!(set(&mut shell, "one", &json!({ "model": "sonnet" })).0.is_err());
        shell.give_to_lead("one", &mut Vec::new());
        // Its messages are not in yet: it shows at once, and is saved once they are.
        let (said, actions) = set(&mut shell, "Session one", &json!({ "provider": "codex", "effort": "high" }));
        assert!(said.is_ok_and(|said| said.contains("Codex")));
        assert!(!actions.iter().any(|action| matches!(action, Action::SaveSession(_))));
        assert_eq!(shell.sessions.iter().find(|known| known.id == "one").expect("one").provider, "codex");
        let mut saved = Session::new(&shell.threads[&lead].session.agent);
        (saved.id, saved.provider) = ("one".into(), Connection::CLAUDE_AGENT.into());
        let mut actions = Vec::new();
        shell.session_loaded("one", Ok(saved), &mut actions);
        assert_eq!(thinks(&shell, "one"), of("codex", "", "high"));
        assert!(actions.iter().any(|action| matches!(action, Action::SaveSession(_))));
    }

    #[test]
    fn the_lead_is_told_what_it_can_choose() {
        let (mut shell, lead, _) = with_choice();
        shell.config.connections.push(Connection::antigravity("Google"));
        let told = calls(&mut shell, &lead, lead::MODELS, &json!({})).0.expect("a list");
        assert!(
            told.contains("# Claude (yours") && told.contains("- Opus 5.5 (its default) [low, medium, high, xhigh]")
        );
        assert!(told.contains("# Router (paid by use)") && told.contains("- GLM 6"), "{told}");
        assert!(!told.contains("Google"), "no choice for a lead's session");
        assert!(told.find("# Claude") < told.find("# Codex") && told.find("# Codex") < told.find("# Router"));
    }
}
