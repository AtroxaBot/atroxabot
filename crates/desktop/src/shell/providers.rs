//! The settings' Providers page: what agents think through. A tool the accounts run (Claude Code, Codex,
//! Antigravity, Grok Build) is one sheet with all there is to it: its version and what updates it, its
//! accounts, and what adds one. The tools that are not on this computer and have no account stand together at
//! the page's foot with their makers' installers. The API providers are a sheet of their own.
//!
//! What else can be done with a provider (renaming it, checking it again, taking it off the list) is behind
//! the dots at its row's end ([`Menu::Provided`]).

#![expect(clippy::many_single_char_names, reason = "p, t, x, y and w are the drawing code's names everywhere")]

use atroxabot_core::{Connection, ConnectionKind, new_id};

use super::group::{Group, MARKED, PAD, UNDER, at_right, button_width, caption, icon_at, note};
use super::menu::Menu;
use super::settings::{Adding, Ends, KEY, NAME, Settings, URL};
use super::tools::Tool;
use super::widgets::chip;
use super::{Cli, Shell, Standing};
use crate::app::Action;
use crate::paint::{Painter, Rect};
use crate::theme;
use crate::tip::Tip;
use crate::ui::{ButtonStyle, Ui, button, icon, id};

/// An API provider offered as a start: what it speaks, its name, its
/// address, and a line about it. The last one is the user's own.
pub(super) const PRESETS: [(ConnectionKind, &str, &str, &str); 6] = [
    (ConnectionKind::ClaudeApi, "Anthropic", "https://api.anthropic.com/v1", "Claude, with an API key"),
    (ConnectionKind::OpenAi, "OpenAI", "https://api.openai.com/v1", "GPT models"),
    (ConnectionKind::OpenAi, "DeepSeek", "https://api.deepseek.com", "DeepSeek's own models"),
    (ConnectionKind::OpenAi, "OpenRouter", "https://openrouter.ai/api/v1", "Many models, one key"),
    (ConnectionKind::OpenAi, "Ollama", "http://localhost:11434/v1", "Models on this computer"),
    (ConnectionKind::OpenAi, "Custom", "", "Any compatible address"),
];
/// The preset the user fills in themselves.
pub(super) const CUSTOM: usize = PRESETS.len() - 1;

/// Where the preset called `name` stands among them, for the tests and the
/// pictures: they mean a provider, not a place in the list.
#[cfg(test)]
pub(super) fn preset(name: &str) -> usize {
    PRESETS.iter().position(|preset| preset.1 == name).expect("a preset of that name")
}

/// How big a provider's mark is on its row.
const MARK: f32 = 20.0;
/// The room between the sheets of two tools.
const BETWEEN: f32 = 12.0;
/// What the page says under the accounts: the one thing no control says.
const ACCOUNTS_NOTE: &str =
    "An account runs the tool you installed, on your own plan. AtroxaBot never sees how you sign in.";

/// What opens the sign-in of `account`, in a terminal.
fn sign_in(account: &Connection) -> Action {
    let boxed = Box::new(account.clone());
    match account.kind {
        ConnectionKind::ClaudeAgent => Action::ClaudeLogin(boxed),
        ConnectionKind::Antigravity | ConnectionKind::Grok => Action::AcpLogin(boxed),
        _ => Action::CodexLogin(boxed),
    }
}

impl Shell {
    /// Takes the provider `connection` off the list. An account's folder, and so its sign-in, stays where it
    /// is; an API provider's key goes with it. The caller saves the settings.
    pub(super) fn drop_provider(&mut self, connection: &Connection) {
        self.config.hide_claude_agent |= connection.id == Connection::CLAUDE_AGENT;
        self.config.connections.retain(|known| known.id != connection.id);
        if connection.kind.is_account() {
            self.forget_account(&connection.id);
        } else {
            self.models.remove(&connection.id);
        }
    }

    /// What the row of `account` on the sheet of `cli` says: its name, then who is signed in to it. One that
    /// was given no name of its own is called by who that is, since its tool's name stands over it already.
    fn account_words(&self, account: &Connection, cli: Cli) -> (String, String) {
        let detail = match self.tool(cli) {
            // The row over the accounts says what is the matter: here, only that it is.
            Tool::Missing => "Not installed".to_owned(),
            _ => self.provider_detail(account),
        };
        if account.name != cli.family() && account.name != cli.name() {
            return (account.name.clone(), detail);
        }
        match detail.split_once(" · ") {
            Some((who, plan)) if who.contains('@') => (who.to_owned(), plan.to_owned()),
            None if detail.contains('@') => (detail, "Signed in".to_owned()),
            _ => ("Your account".to_owned(), detail),
        }
    }

    /// The first row of a tool's sheet: what it is, in which version, and what installs or updates it, which
    /// is its maker's own doing in a terminal the user sees. `wanted` says accounts wait for it.
    fn tool_row(
        &self,
        p: &mut Painter,
        ui: &mut Ui,
        group: &mut Group,
        (cli, wanted): (Cli, bool),
        actions: &mut Vec<Action>,
    ) {
        let (name, family, maker) = (cli.name(), cli.family(), cli.maker());
        let installing = self.is_installing(cli);
        let (detail, act) = match self.tool(cli) {
            Tool::Installed(version) => {
                let version = if version.is_empty() { String::new() } else { format!(" {version}") };
                (format!("Runs {name}{version}"), Some(("Update", ButtonStyle::Soft, Action::UpdateTool(cli))))
            }
            Tool::Missing => {
                let style = if wanted && !installing { ButtonStyle::Primary } else { ButtonStyle::Soft };
                let detail = if installing {
                    "Finish in the installer's window, then come back here.".to_owned()
                } else if wanted {
                    format!("{name} is not installed. {maker}'s own installer opens in a terminal.")
                } else {
                    // Its tool is named where that is not what the row is called already.
                    if name == family { format!("By {maker}") } else { format!("{name}, by {maker}") }
                };
                (detail, Some(("Install", style, Action::Install(cli))))
            }
            Tool::Unknown => (format!("Looking for {name}…"), None),
        };
        let (row, mark) = group.marked(p, (family, &detail), 110.0);
        self.mark_of(p, (&family.to_lowercase(), cli.kind()), mark, MARK, p.theme.text);
        let Some((label, style, action)) = act else { return };
        let at = at_right(row, button_width(p, label), 0.0);
        if label == "Update" {
            ui.tip(id(("update-tool", family)), at, || {
                Tip::text(if cli.updates_itself() {
                    format!("{name} updates itself as it runs; this does it now, in a terminal")
                } else {
                    format!("Updates {name}, in a terminal")
                })
            });
        }
        if button(p, ui, at, label, style, true) {
            actions.push(action);
        }
    }
}

impl Settings {
    /// The Providers page. Returns where it ends.
    pub(super) fn providers(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> f32 {
        let mut changed = false;
        let (mut y, _) = caption(p, ui, (x, y, w), "Accounts", None);
        // Those of the tools that are here, or that have an account; the others wait at the page's foot.
        let known = shell.config.all_connections();
        let has_account = |cli: Cli| known.iter().any(|account| account.kind == cli.kind());
        let (mine, others): (Vec<Cli>, Vec<Cli>) =
            Cli::ALL.into_iter().partition(|cli| has_account(*cli) || matches!(shell.tool(*cli), Tool::Installed(_)));
        for cli in mine {
            let mut group = Group::open(p, cli.family(), (x, y, w));
            changed |= self.accounts(p, ui, &mut group, cli, shell, actions);
            y = group.close(p, ui) + BETWEEN;
        }
        y = note(p, (x, y, w), ACCOUNTS_NOTE) + UNDER;

        // What a session does when its account's usage limit stops it.
        let out = shell.out_of_limits();
        let mut group = Group::open(p, "limits", (x, y, w));
        group.choice(p, ui, shell, ("When an account runs out", out.detail()), (out.label(), Menu::OutOfLimits));
        y = group.close(p, ui) + UNDER;

        let (top, _) = caption(p, ui, (x, y, w), "API providers", None);
        let mut group = Group::open(p, "apis", (x, top, w));
        changed |= self.api_providers(p, ui, &mut group, shell, actions);
        y = group.close(p, ui);

        let waiting: Vec<Cli> = others.into_iter().filter(|cli| shell.tool(*cli) == Tool::Missing).collect();
        if !waiting.is_empty() {
            let (top, _) = caption(p, ui, (x, y + UNDER, w), "Also works with", None);
            let mut group = Group::open(p, "others", (x, top, w));
            for cli in waiting {
                shell.tool_row(p, ui, &mut group, (cli, false), actions);
            }
            y = group.close(p, ui);
        }
        if changed {
            actions.push(Action::SaveConfig);
        }
        y
    }

    /// The sheet of one tool: itself, then its accounts, each signed in to one, and what adds another.
    /// Nothing can be added to a tool that is not installed. Returns whether the settings changed.
    fn accounts(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        group: &mut Group,
        cli: Cli,
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> bool {
        let kind = cli.kind();
        shell.tool_row(p, ui, group, (cli, true), actions);
        let missing = shell.tool(cli) == Tool::Missing;
        let mut changed = false;
        for (index, account) in shell.config.all_connections().iter().enumerate() {
            if account.kind != kind {
                continue;
            }
            let (title, detail) = shell.account_words(account, cli);
            let signs_in = !missing && shell.standing(account) == Standing::SignedOut;
            let room = if signs_in { 130.0 } else { 40.0 };
            let words = if self.is_renaming(&account.id) { ("", " ") } else { (title.as_str(), &*detail) };
            let row = group.indented(p, words, room);
            changed |= self.provider_ends(p, ui, row, (index, account), room, shell);
            let label = "Sign in";
            if signs_in && button(p, ui, at_right(row, button_width(p, label), 34.0), label, ButtonStyle::Primary, true)
            {
                actions.push(sign_in(account));
            }
        }
        match self.adding {
            Adding::PickAccount(of) if of == kind => {
                let mut mark = (0.0, 0.0);
                let there =
                    format!("Whoever \u{201c}{}\u{201d} is signed in as there, with its settings.", cli.command());
                if group.leads(p, ui, ("The one in your terminal", &there), "", Some(&mut mark)) {
                    shell.add_own_account(kind, actions);
                    changed = true;
                    self.add(Adding::Nothing);
                }
                let apart = ("A separate account", "With a sign-in, settings and history of its own.");
                if group.leads(p, ui, apart, "", Some(&mut mark)) {
                    self.add(Adding::Account(kind));
                }
                if group.cancel(p, ui, MARKED) {
                    self.add(Adding::Nothing);
                }
            }
            Adding::Account(of) if of == kind => changed |= self.name_account(p, ui, group, kind, shell, actions),
            _ => {
                if !missing && shell.tool(cli) != Tool::Unknown && group.add(p, ui, "Add account", MARKED) {
                    // With the one in the terminal on the list already, there is nothing to choose.
                    let own = shell.has_own_account(kind);
                    self.add(if own { Adding::Account(kind) } else { Adding::PickAccount(kind) });
                }
            }
        }
        changed
    }

    /// The form that names an account kept apart, which then signs in. Returns whether one was added.
    fn name_account(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        group: &mut Group,
        kind: ConnectionKind,
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> bool {
        let form = self.form(p, group, 120.0, MARKED);
        let field = Rect::new(form.x + MARKED, form.y + 14.0, form.w - MARKED - PAD, 42.0);
        self.field(p, ui, NAME, field, "A name for it: Work, Personal …");
        let name = self.fields.text(NAME).trim().to_owned();
        match self.ends(p, ui, form, "Add and sign in", !name.is_empty()) {
            Some(Ends::Left) => self.add(Adding::Nothing),
            Some(Ends::Done) => {
                self.add(Adding::Nothing);
                let made = match kind {
                    ConnectionKind::ClaudeAgent => Connection::claude_account(&name),
                    ConnectionKind::Antigravity => Connection::antigravity_account(&name),
                    ConnectionKind::Grok => Connection::grok_account(&name),
                    _ => Connection::codex_account(&name),
                };
                match made {
                    Ok(account) => {
                        shell.signing_in(&account);
                        actions.push(sign_in(&account));
                        shell.config.connections.push(account);
                        return true;
                    }
                    Err(e) => shell.notify(format!("The account could not be added: {e}")),
                }
            }
            None => {}
        }
        false
    }

    /// What the row of a provider ends with: the dots, which open what else can be done with it; and, while
    /// it is being renamed, the box for its name. `index` is its place among all of them. Returns whether it
    /// got another name.
    fn provider_ends(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        row: Rect,
        (index, connection): (usize, &Connection),
        room: f32,
        shell: &mut Shell,
    ) -> bool {
        let menu = Menu::Provided(index);
        let (at, clicked) = icon_at(p, ui, row, 0, icon::MORE);
        if clicked {
            shell.toggle_menu(menu, at);
        }
        let name = self.name_field(p, ui, row, (&connection.id, &connection.name), (MARKED, room + PAD));
        name.is_some_and(|name| {
            shell.config.rename_connection(&connection.id, &name);
            true
        })
    }

    /// The API providers, and what adds one. Returns whether the settings changed.
    fn api_providers(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        group: &mut Group,
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> bool {
        let ink = p.theme.text;
        let mut changed = false;
        for (index, connection) in shell.config.all_connections().iter().enumerate() {
            if connection.kind.is_account() {
                continue;
            }
            let key = if connection.api_key.is_some() { "key saved" } else { "no key" };
            let detail = format!("{} · {key}", connection.host());
            let words = if self.is_renaming(&connection.id) { ("", " ") } else { (connection.name.as_str(), &*detail) };
            let (row, mark) = group.marked(p, words, 40.0);
            shell.provider_mark(p, connection, mark, MARK, ink);
            changed |= self.provider_ends(p, ui, row, (index, connection), 40.0, shell);
        }
        match self.adding {
            Adding::PickProvider => {
                for (index, (kind, name, _, about)) in PRESETS.iter().enumerate() {
                    let mut mark = (0.0, 0.0);
                    if group.leads(p, ui, (name, ""), about, Some(&mut mark)) {
                        self.add(Adding::Provider(index));
                    }
                    if index == CUSTOM {
                        icon::draw(p, icon::LINK, mark, MARK - 3.0, ink);
                    } else {
                        shell.mark_of(p, (&name.to_lowercase(), *kind), mark, MARK, ink);
                    }
                }
                if group.cancel(p, ui, MARKED) {
                    self.add(Adding::Nothing);
                }
            }
            Adding::Provider(preset) => changed |= self.add_provider(p, ui, group, preset, shell, actions),
            _ => {
                if group.add(p, ui, "Add an API provider", MARKED) {
                    self.add(Adding::PickProvider);
                }
            }
        }
        changed
    }

    /// The form an API provider is added with: its key, and for one of the user's own its name, its address
    /// and what it speaks. Returns whether one was.
    fn add_provider(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        group: &mut Group,
        preset: usize,
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> bool {
        let t = p.theme;
        let (kind, name, url, _) = PRESETS[preset.min(CUSTOM)];
        let custom = preset == CUSTOM;
        let form = self.form(p, group, if custom { 248.0 } else { 154.0 }, PAD);
        let (x, w) = (form.x + PAD, form.w - 2.0 * PAD);
        let title = if custom { "A provider of your own" } else { name };
        let wide = p.label(title, theme::LABEL, x, form.y + 16.0, t.text);
        p.label(url, theme::ROW_NOTE, x + wide + 10.0, form.y + 16.5, t.text_muted);
        let mut y = form.y + 44.0;
        if custom {
            let half = (w - 10.0) * 0.5;
            self.field(p, ui, NAME, Rect::new(x, y, half, 42.0), "Name");
            let address = Rect::new(x + half + 10.0, y, half, 42.0);
            self.field(p, ui, URL, address, "Address, e.g. https://host/v1");
            y += 52.0;
            p.label("It speaks", theme::SMALL, x, y + 6.0, t.text_muted);
            let mut at = x + 72.0;
            for (speaks, label) in
                [(ConnectionKind::OpenAi, "OpenAI's API"), (ConnectionKind::ClaudeApi, "Anthropic's API")]
            {
                let width = p.layout(label, theme::SMALL, None).width() + 26.0;
                if chip(p, ui, Rect::new(at, y, width, 30.0), label, self.custom_kind == speaks) {
                    self.custom_kind = speaks;
                }
                at += width + 8.0;
            }
            y += 42.0;
        }
        let hint = if url.contains("localhost") { "API key (not needed for a local server)" } else { "API key" };
        self.field(p, ui, KEY, Rect::new(x, y, w, 42.0), hint);
        let address = if custom { self.fields.text(URL).trim().to_owned() } else { url.to_owned() };
        let valid = address.starts_with("https://") || address.starts_with("http://");
        match self.ends(p, ui, form, "Add provider", valid) {
            // Back to the choice of one: another click there leaves it.
            Some(Ends::Left) => self.add(Adding::PickProvider),
            Some(Ends::Done) => {
                let typed = self.fields.text(NAME).trim();
                let key = self.fields.text(KEY).trim();
                let mut connection = Connection {
                    id: new_id(),
                    kind: if custom { self.custom_kind } else { kind },
                    name: if custom { typed.to_owned() } else { name.to_owned() },
                    base_url: address,
                    api_key: (!key.is_empty()).then(|| key.to_owned()),
                    ..Connection::default()
                };
                if connection.name.is_empty() {
                    let host = connection.host().to_owned();
                    connection.name = host;
                }
                shell.want_models(&connection, actions);
                shell.config.connections.push(connection);
                self.add(Adding::Nothing);
                return true;
            }
            None => {}
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use atroxabot_core::{Agent, ClaudeInfo, Config};

    use super::*;

    #[test]
    fn the_providers_offered_stand_in_their_order() {
        let names: Vec<&str> = PRESETS.iter().map(|preset| preset.1).collect();
        assert_eq!(names, ["Anthropic", "OpenAI", "DeepSeek", "OpenRouter", "Ollama", "Custom"]);
        assert_eq!(preset("Custom"), CUSTOM, "the user's own comes last");
        // Each but the user's own has an address, and a mark of its platform to wear.
        for (_, name, url, _) in &PRESETS[..CUSTOM] {
            assert!(url.starts_with("http"), "{name}");
            assert!(crate::logo::Logo::named(name).is_some(), "{name}");
        }
    }

    #[test]
    fn an_account_without_a_name_of_its_own_is_called_by_who_is_signed_in() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let own = Connection::claude_agent();
        let words = |shell: &Shell, account: &Connection| {
            let (title, detail) = shell.account_words(account, Cli::Claude);
            (title, detail)
        };
        // Nothing is known of it yet: not its tool's name a second time.
        assert_eq!(words(&shell, &own).0, "Your account");
        let mut info = ClaudeInfo::default();
        info.account.email = "me@example.com".into();
        info.account.subscription = "Claude Max".into();
        shell.claude_info(&own.id, Ok(info));
        assert_eq!(words(&shell, &own), ("me@example.com".to_owned(), "Claude Max".to_owned()));
        // The name the user gave it is what it goes by.
        let work = Connection { name: "Work".into(), ..own.clone() };
        assert_eq!(words(&shell, &work), ("Work".to_owned(), "me@example.com · Claude Max".to_owned()));
        // While others look, nobody's address is said.
        shell.config.streamer = true;
        assert_eq!(words(&shell, &own).0, "Your account");
    }

    #[test]
    fn a_provider_is_renamed_checked_and_taken_off_from_its_dots() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let router = Connection {
            id: "router".into(),
            kind: ConnectionKind::OpenAi,
            name: "OpenRouter".into(),
            base_url: "https://openrouter.ai/api/v1".into(),
            ..Connection::default()
        };
        shell.config.connections.extend([Connection::codex("Codex"), router]);
        let at = |shell: &Shell, name: &str| {
            let all = shell.config.all_connections();
            Menu::Provided(all.iter().position(|known| known.name == name).expect("it is on the list"))
        };
        // An API has nothing to check; both can go.
        assert_eq!(shell.values_of(at(&shell, "OpenRouter")), ["rename", "remove"]);
        assert_eq!(shell.values_of(at(&shell, "Codex")), ["rename", "check", "remove"]);
        let mut actions = Vec::new();
        shell.choose(at(&shell, "Codex"), "check", &mut actions);
        assert!(matches!(&actions[..], [Action::ProbeCodex(asked)] if asked.name == "Codex"));
        // Renaming opens the box on its row, on the page it was asked from.
        shell.modal =
            Some(super::super::Modal::Settings(Box::new(Settings::new(super::super::settings::Tab::Providers))));
        shell.choose(at(&shell, "OpenRouter"), "rename", &mut actions);
        let Some(super::super::Modal::Settings(page)) = &shell.modal else { panic!("the page stays") };
        assert!(page.is_renaming("router"));
        actions.clear();
        shell.choose(at(&shell, "OpenRouter"), "remove", &mut actions);
        shell.choose(at(&shell, "Codex"), "remove", &mut actions);
        assert!(shell.config.connections.is_empty());
        assert_eq!(actions.iter().filter(|action| matches!(action, Action::SaveConfig)).count(), 2);
        // Claude Code's own account is built in: it only leaves the list.
        let claude = shell.config.all_connections().remove(0).name;
        shell.choose(at(&shell, &claude), "remove", &mut actions);
        assert!(shell.config.hide_claude_agent && shell.config.all_connections().is_empty());
        // A list that was open for one that is gone does nothing.
        shell.choose(Menu::Provided(7), "remove", &mut actions);
    }
}
