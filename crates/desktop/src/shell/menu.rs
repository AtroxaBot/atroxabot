//! Drop-down lists: the model (and effort) under the message box, the
//! provider and folder in the top bar, the branch in the side panel, and the
//! dropdowns of the agent editor and the settings. One list is open at a
//! time, over everything else.

use arboard::Clipboard;
use atroxabot_core::speech::{Quiet, tidy};
use atroxabot_core::{Autonomy, Connection, ConnectionKind, KnownModel};
use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::CursorIcon;

use super::agent_form::{VOICES, autonomy_hint};
use super::limits::OutOfLimits;
use super::settings::{Settings, Tab};
use super::widgets::{Scroll, chip, toggle, veiled};
use super::{Account, AcpAccount, Cli, CodexAccount, INSTALLING, Modal, Models, Shell, folder_label};
use crate::app::Action;
use crate::cores;
use crate::editor::Editor;
use crate::image::Lookup;
use crate::logo::{Logo, Picture};
use crate::notice::{self, When};
use crate::paint::{Color, Painter, Rect, fade};
use crate::speech::Speak;
use crate::theme;
use crate::tray::CloseAction;
use crate::ui::{Ui, edit_key, icon, id};

/// Which list is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Menu {
    /// The selected agent's model (and effort), from its provider's list or typed.
    Model,
    /// The folder the session works in.
    Folder,
    /// The provider the selected agent thinks through.
    Provider,
    /// The branch checked out in the session's folder.
    Branch,
    /// What can be done with the provider at this place among all of them, in the settings.
    Provided(usize),
    /// The agent editor's provider.
    FormProvider,
    /// The agent editor's autonomy.
    FormAutonomy,
    /// The agent editor's voice provider.
    FormVoice,
    /// What closing the window does, in the settings.
    Close,
    /// When an unused worktree is cleaned up, in the settings.
    WorktreeIdle,
    /// What happens when an account's usage limit stops a turn, in the settings.
    OutOfLimits,
    /// How many sessions a lead has at work at once, in the settings.
    LeadAtOnce,
    /// How many cores what agents run leaves alone, in the settings.
    CoresFree,
    /// When the system shows a notification, in the settings.
    NotifyWhen,
    /// Which turns are too short for a notification, in the settings.
    NotifyLonger,
    /// The language the user speaks, in the settings.
    SpeechLanguage,
    /// The microphone that hears them, in the settings.
    Microphone,
    /// The provider that tidies what they said, in the settings.
    TidyProvider,
    /// That provider's model for it, in the settings.
    TidyModel,
    /// How long a speech model stays loaded, in the settings.
    SpeechKeep,
    /// How long what was dictated is kept, in the settings.
    SpeechHistory,
    /// What becomes of other programs' sound while the user speaks, in the settings.
    SpeechQuiet,
}

impl Menu {
    /// Whether it opens under its button (in a form) rather than over it.
    fn below(self) -> bool {
        self != Self::Model
    }

    /// Whether what is typed narrows it (and may name a choice of its own).
    pub(super) fn typed(self) -> bool {
        self == Self::Model
    }
}

/// An open list.
pub(super) struct MenuState {
    /// Which one.
    pub menu: Menu,
    /// The button it hangs from.
    anchor: Rect,
    /// Where it was drawn last frame; the mouse belongs to it there.
    pub rect: Rect,
    /// What was typed to narrow the models, or to name one not listed.
    query: Editor,
    scroll: Scroll,
    /// Whether the row `More models` is open: its choices are listed to its right.
    flyout_open: bool,
    /// How far those choices are scrolled.
    flyout_scroll: Scroll,
    /// Where the mouse last was on the `More models` row: on the way from
    /// there to its choices, the choices stay open.
    flyout_from: Option<(f32, f32)>,
    /// Where those choices were drawn last frame, while they show.
    flyout: Option<Rect>,
}

impl MenuState {
    /// What is typed to narrow it.
    pub(super) fn query(&mut self) -> &mut Editor {
        &mut self.query
    }

    /// Something else narrows it now: it shows from its top.
    pub(super) fn narrowed(&mut self) {
        self.scroll.reset();
    }

    /// Whether `at` is on the list, or on the choices beside it, as they were drawn last.
    fn holds(&self, at: (f32, f32)) -> bool {
        self.rect.contains(at) || self.flyout.is_some_and(|choices| choices.contains(at))
    }
}

/// One choice.
#[derive(Default)]
struct Item {
    /// What choosing it stores.
    value: String,
    glyph: Option<char>,
    /// The provider whose mark the row wears instead of a glyph.
    provider: Option<Connection>,
    label: String,
    detail: String,
    selected: bool,
    /// A note rather than a choice (the list is loading).
    inert: bool,
    /// Says what else the user works on: in streamer mode it shows only under the mouse.
    private: bool,
    /// Set apart from the choices above it by a line.
    apart: bool,
    /// The choices a row opens to the right with (`More models`): none for a choice itself.
    more: Vec<Item>,
    /// A switch, on or off, rather than a choice: the row wears one, and
    /// flipping it leaves the list open.
    switch: Option<bool>,
}

/// A model a provider offers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ModelChoice {
    /// What the provider calls it.
    pub value: String,
    /// The full name of the model it stands for, where its value may be an alias; empty elsewhere.
    pub full: String,
    /// Its name, e.g. `Opus 5.5`.
    pub label: String,
    /// A line about it.
    pub detail: String,
    /// The efforts it takes, weakest first.
    pub efforts: Vec<String>,
    /// The effort its provider says it thinks at unless told otherwise; empty when it does not say.
    pub usual: String,
    /// An earlier version of a model that is listed too: offered under the current ones.
    pub earlier: bool,
}

/// The efforts offered where a provider does not say which a model takes.
const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// The icon of a level of autonomy.
pub(super) fn autonomy_glyph(level: Autonomy) -> char {
    match level {
        Autonomy::Ask => icon::SHIELD,
        Autonomy::Edits => icon::PEN,
        Autonomy::Auto => icon::SPARKLES,
        Autonomy::Full => icon::ZAP,
        Autonomy::ReadOnly => icon::EYE,
    }
}

/// The kind of provider whose mark is filed under `key` (what [`icon_key`]
/// gives): an API's where it is no account's.
pub(super) fn kind_of_mark(key: &str) -> ConnectionKind {
    match key {
        "claude" => ConnectionKind::ClaudeAgent,
        "codex" => ConnectionKind::Codex,
        "antigravity" => ConnectionKind::Antigravity,
        "grok" => ConnectionKind::Grok,
        "anthropic" => ConnectionKind::ClaudeApi,
        _ => ConnectionKind::OpenAi,
    }
}

/// What a provider's own picture is filed under in the user's `icons`
/// folder: `claude`, `anthropic`, or the name in an API's address
/// (`openrouter` of `openrouter.ai`).
pub(super) fn icon_key(connection: &Connection) -> String {
    match connection.kind {
        ConnectionKind::ClaudeAgent => "claude".to_owned(),
        ConnectionKind::Codex => "codex".to_owned(),
        ConnectionKind::Antigravity => "antigravity".to_owned(),
        ConnectionKind::Grok => "grok".to_owned(),
        ConnectionKind::ClaudeApi => "anthropic".to_owned(),
        ConnectionKind::OpenAi => {
            let host = connection.host().split(':').next().unwrap_or_default();
            let mut labels = host.rsplit('.');
            let last = labels.next().unwrap_or_default();
            labels.next().unwrap_or(last).to_lowercase()
        }
    }
}

/// The effort a model starts at: what its provider says, and otherwise
/// Sonnet thinks hard, the others at medium.
fn default_effort(model: &ModelChoice) -> &str {
    let named =
        |family: &str| model.value.to_lowercase().contains(family) || model.label.to_lowercase().contains(family);
    if !model.usual.is_empty() {
        &model.usual
    } else if named("sonnet") {
        "high"
    } else {
        "medium"
    }
}

/// An effort as a menu shows it.
pub(super) fn effort_label(effort: &str) -> &str {
    match effort {
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "Extra",
        "max" => "Max",
        "none" => "None",
        "minimal" => "Minimal",
        "ultra" => "Ultra",
        other => other,
    }
}

impl Shell {
    /// Opens `menu` at the button `anchor`.
    pub(super) fn open_menu(&mut self, menu: Menu, anchor: Rect) {
        self.menu = Some(MenuState {
            menu,
            anchor,
            rect: anchor,
            query: Editor::default(),
            scroll: Scroll::default(),
            flyout_open: false,
            flyout_scroll: Scroll::default(),
            flyout_from: None,
            flyout: None,
        });
    }

    /// Puts the open list away when what it hangs from is about to move: a list stays where its button was
    /// as it opened, and would be left behind. That is a wheel turned beside the list, which scrolls what
    /// is under the mouse there (on the list it is the list's own), and a window of another size, which
    /// lays everything out anew. Called before anything of the frame is drawn.
    pub(super) fn menu_goes_with_its_button(&mut self, ui: &Ui, view: Rect) {
        let size = (view.w, view.h);
        let before = self.laid_out.replace(size);
        let resized = before.is_some_and(|was| (was.0 - size.0).abs() > 0.5 || (was.1 - size.1).abs() > 0.5);
        let turned = ui.scroll != 0.0 || ui.scroll_x != 0.0;
        if resized || (turned && self.menu.as_ref().is_some_and(|open| !open.holds(ui.mouse))) {
            self.menu = None;
        }
    }

    /// Opens `menu` at `anchor`, or closes it if it is the one open.
    pub(super) fn toggle_menu(&mut self, menu: Menu, anchor: Rect) {
        if self.menu_open(menu) {
            self.menu = None;
        } else {
            self.open_menu(menu, anchor);
        }
    }

    /// Whether `menu` is the list that is open.
    pub(super) fn menu_open(&self, menu: Menu) -> bool {
        self.menu.as_ref().is_some_and(|state| state.menu == menu)
    }

    /// The icon of a kind of provider called `name` (or filed under it).
    pub(super) fn preset_glyph(kind: ConnectionKind, name: &str) -> char {
        let name = name.to_lowercase();
        match kind {
            ConnectionKind::ClaudeAgent => icon::SPARKLES,
            ConnectionKind::Codex | ConnectionKind::Antigravity | ConnectionKind::Grok => icon::TERMINAL,
            ConnectionKind::ClaudeApi => icon::KEY,
            ConnectionKind::OpenAi if name.contains("openrouter") => icon::ROUTE,
            ConnectionKind::OpenAi if name.contains("openai") => icon::HEXAGON,
            ConnectionKind::OpenAi if name.contains("ollama") || name.contains("localhost") => icon::SERVER,
            ConnectionKind::OpenAi => icon::PLUG,
        }
    }

    /// Draws a provider's mark `size` across at `center`: the user's
    /// picture of it when there is one, else its platform's logo (in the
    /// platform's colour, or `ink` where it has none), else an icon.
    pub(super) fn provider_mark(
        &self,
        p: &mut Painter,
        connection: &Connection,
        center: (f32, f32),
        size: f32,
        ink: Color,
    ) {
        self.mark_of(p, (&icon_key(connection), connection.kind), center, size, ink);
    }

    /// [`Shell::provider_mark`] for a provider known only by the key its
    /// mark is filed under (`claude`, `codex`, an API's host name) and
    /// its kind: one that was removed, as its usage records keep it.
    pub(super) fn mark_of(
        &self,
        p: &mut Painter,
        (key, kind): (&str, ConnectionKind),
        center: (f32, f32),
        size: f32,
        ink: Color,
    ) {
        let rect = Rect::new(center.0 - size * 0.5, center.1 - size * 0.5, size, size);
        let pictured =
            self.icons.get(key).is_some_and(|path| matches!(p.image(path, rect, size * 0.22), Lookup::Ready(_)));
        if pictured {
            return;
        }
        // Its platform's own picture, as faint as the ink it stands among.
        if let Some(picture) = Picture::named(key) {
            p.mark(picture, center, size, ink[3]);
            return;
        }
        let ink = theme::provider_color(key).unwrap_or(ink);
        match Logo::named(key) {
            Some(logo) => p.logo(logo, center, size, ink),
            None => icon::draw(p, Self::preset_glyph(kind, key), center, size - 1.0, ink),
        }
    }

    /// Who an account is signed in as, on one line: its email address (unless
    /// streamer mode keeps those off the screen) and its plan.
    fn signed_in_as(&self, email: &str, plan: &str) -> String {
        let email = if self.config.streamer { "" } else { email };
        match (email.is_empty(), plan.is_empty()) {
            (true, true) => "Signed in".to_owned(),
            (true, false) => format!("Signed in · {plan}"),
            (false, true) => email.to_owned(),
            (false, false) => format!("{email} · {plan}"),
        }
    }

    /// One line on a provider: an account's sign-in, or where an API goes.
    pub(super) fn provider_detail(&self, connection: &Connection) -> String {
        if connection.kind == ConnectionKind::Codex {
            return match self.codex.get(&connection.id) {
                Some(CodexAccount::Ready(info)) => match &info.account {
                    None => "Not signed in".to_owned(),
                    Some(account) if account.email.is_empty() && account.kind == "apiKey" => {
                        "Signed in with an API key".to_owned()
                    }
                    Some(account) => {
                        // Codex names a plan in lower case: `plus`, `pro`.
                        let mut plan = account.plan.clone();
                        if let Some(first) = plan.get_mut(..1) {
                            first.make_ascii_uppercase();
                        }
                        self.signed_in_as(&account.email, &plan)
                    }
                },
                Some(CodexAccount::Missing) if self.is_installing(Cli::Codex) => INSTALLING.to_owned(),
                Some(CodexAccount::Missing) => "Codex is not installed".to_owned(),
                Some(CodexAccount::Failed(why)) => why.clone(),
                Some(CodexAccount::Checking) | None => "Checking…".to_owned(),
            };
        }
        if let Some(cli) = Cli::of(connection.kind).filter(|_| connection.kind.is_acp()) {
            // Antigravity and Grok do not say who is signed in, only whether someone is.
            let tool = cli.name();
            return match self.acp.get(&connection.id) {
                Some(AcpAccount::Ready(info)) if info.signed_in => "Signed in".to_owned(),
                Some(AcpAccount::Ready(_)) => "Not signed in".to_owned(),
                Some(AcpAccount::Missing) if self.is_installing(cli) => INSTALLING.to_owned(),
                Some(AcpAccount::Missing) => format!("{tool} is not installed"),
                Some(AcpAccount::Failed(why)) => why.clone(),
                Some(AcpAccount::Checking) | None if cli == Cli::Antigravity => {
                    "Checking: Antigravity takes a minute to start".to_owned()
                }
                Some(AcpAccount::Checking) | None => "Checking…".to_owned(),
            };
        }
        if connection.kind != ConnectionKind::ClaudeAgent {
            return format!("{} · {}", connection.kind.label(), connection.host());
        }
        match self.claude.get(&connection.id) {
            Some(Account::Ready(info)) if info.account.email.is_empty() => "Not signed in".to_owned(),
            Some(Account::Ready(info)) => self.signed_in_as(&info.account.email, &info.account.subscription),
            Some(Account::Missing) if self.is_installing(Cli::Claude) => INSTALLING.to_owned(),
            Some(Account::Missing) => "Claude Code is not installed".to_owned(),
            Some(Account::Failed(why)) => why.clone(),
            Some(Account::Checking) | None => "Checking…".to_owned(),
        }
    }

    /// The models `connection` offers, its default first. Empty while they
    /// are being fetched or when they could not be.
    pub(super) fn model_choices(&self, connection: &Connection) -> Vec<ModelChoice> {
        if connection.kind == ConnectionKind::Codex {
            let Some(CodexAccount::Ready(info)) = self.codex.get(&connection.id) else { return Vec::new() };
            // What Codex's own picker lists, the model it picks by itself first.
            let mut choices: Vec<(bool, ModelChoice)> = info
                .models
                .iter()
                .filter(|model| !model.hidden && !model.id.is_empty())
                .map(|model| {
                    let choice = ModelChoice {
                        value: model.id.clone(),
                        label: if model.name.is_empty() { model.id.clone() } else { model.name.clone() },
                        detail: model.description.clone(),
                        efforts: model.efforts.clone(),
                        usual: model.default_effort.clone(),
                        ..ModelChoice::default()
                    };
                    (model.is_default, choice)
                })
                .collect();
            choices.sort_by_key(|(default, _)| !default);
            return choices.into_iter().map(|(_, choice)| choice).collect();
        }
        if connection.kind.is_acp() {
            let Some(AcpAccount::Ready(info)) = self.acp.get(&connection.id) else { return Vec::new() };
            let catalog = &info.catalog;
            let levels = |model: &str| {
                let of = info.efforts.iter().find(|(of, _)| of == model);
                of.map(|(_, levels)| levels.iter().map(|level| level.id.clone()).collect()).unwrap_or_default()
            };
            let mut choices: Vec<ModelChoice> = (catalog.models.iter())
                .filter(|model| !model.id.is_empty())
                .map(|model| ModelChoice {
                    value: model.id.clone(),
                    label: if model.name.is_empty() { model.id.clone() } else { model.name.clone() },
                    detail: model.description.clone(),
                    efforts: levels(&model.id),
                    // It says the level in use of the model it picks by itself only.
                    usual: if model.id == catalog.model { catalog.effort.clone() } else { String::new() },
                    ..ModelChoice::default()
                })
                .collect();
            // What the agent's own picker lists, the model it picks by itself first.
            choices.sort_by_key(|choice| choice.value != catalog.model);
            return choices;
        }
        if connection.kind == ConnectionKind::ClaudeAgent {
            let Some(Account::Ready(info)) = self.claude.get(&connection.id) else { return Vec::new() };
            // Every model Claude Code lists for the account. Aliases of one model (`default`, `opus`) are
            // listed once: the first is the default. Of a family listed in several versions (Fable 5.1
            // beside 5.2), the newest is among the current ones and the others follow them, family by
            // family, newest first.
            let earlier = |model: &atroxabot_core::ClaudeModel| {
                let Some((family, version)) = model_parts(&model.resolved) else { return false };
                let beats = |other: &atroxabot_core::ClaudeModel| {
                    model_parts(&other.resolved).is_some_and(|(theirs, newer)| theirs == family && newer > version)
                };
                info.models.iter().any(beats)
            };
            let mut seen: Vec<&str> = Vec::new();
            let mut choices = Vec::new();
            // Where each earlier one goes: after the current ones, by its family's place among them.
            let mut families: Vec<&str> = Vec::new();
            let mut places: Vec<(bool, usize, Vec<u32>)> = Vec::new();
            for model in &info.models {
                let earlier = earlier(model);
                if !model.resolved.is_empty() {
                    if seen.contains(&model.resolved.as_str()) {
                        continue;
                    }
                    seen.push(&model.resolved);
                }
                // Its name comes from the model it stands for; what Claude Code says of it goes under it.
                let (first, about) = model.description.split_once(" · ").unwrap_or((&model.description, ""));
                let label = model_name(&model.resolved)
                    .or_else(|| Some(first.to_owned()).filter(|first| !first.is_empty()))
                    .unwrap_or_else(|| model.display_name.clone());
                let detail =
                    if about.is_empty() || first == label { about.to_owned() } else { model.description.clone() };
                let (family, version) = model_parts(&model.resolved).unwrap_or_default();
                if !earlier && !family.is_empty() && !families.contains(&family) {
                    families.push(family);
                }
                places.push((
                    earlier,
                    families.iter().position(|known| *known == family).unwrap_or(usize::MAX),
                    version,
                ));
                choices.push(ModelChoice {
                    value: model.value.clone(),
                    full: model.resolved.clone(),
                    label,
                    // What an earlier version is for is what its family's current one says.
                    detail: if earlier { String::new() } else { detail },
                    efforts: model.efforts.clone(),
                    usual: String::new(),
                    earlier,
                });
            }
            // The current ones stay as Claude Code lists them.
            let mut order: Vec<usize> = (0..choices.len()).collect();
            order.sort_by(|a, b| {
                let ((a_earlier, a_family, a_version), (b_earlier, b_family, b_version)) = (&places[*a], &places[*b]);
                let earlier = a_earlier.cmp(b_earlier);
                if *a_earlier { earlier.then(a_family.cmp(b_family)).then(b_version.cmp(a_version)) } else { earlier }
            });
            let mut choices: Vec<Option<ModelChoice>> = choices.into_iter().map(Some).collect();
            return order.into_iter().filter_map(|at| choices.get_mut(at).and_then(Option::take)).collect();
        }
        let Some(Models::Ready(models)) = self.models.get(&connection.id) else { return Vec::new() };
        let mut choices: Vec<ModelChoice> = models
            .iter()
            .map(|model| ModelChoice {
                value: model.id.clone(),
                label: if model.name.is_empty() { model.id.clone() } else { model.name.clone() },
                detail: if model.name.is_empty() { String::new() } else { model.id.clone() },
                efforts: model.reasoning_levels.clone(),
                usual: model.default_effort.clone(),
                ..ModelChoice::default()
            })
            .collect();
        // The app's usual Claude model leads Anthropic's list, whatever its order.
        if connection.kind == ConnectionKind::ClaudeApi
            && let Some(at) = choices.iter().position(|choice| choice.value == super::DEFAULT_CLAUDE)
            && let Some(leading) = choices.get_mut(..=at)
        {
            leading.rotate_right(1);
        }
        choices
    }

    /// The models `connection` offers, or what it offered the last time while it has not said.
    pub(super) fn offered(&self, connection: &Connection) -> Vec<ModelChoice> {
        let choices = self.model_choices(connection);
        if !choices.is_empty() {
            return choices;
        }
        self.known_models.get(&connection.id).into_iter().flatten().map(ModelChoice::from).collect()
    }

    /// The model `chosen` stands for on `connection`: the one named, or the
    /// provider's default when none is. While an account has not said what it
    /// offers, what it offered the last time says it ([`Shell::known_models`]).
    ///
    /// A session keeps the name its model was picked by, and an account does not
    /// always list a model by the same one: Claude Code lists Fable as `fable`
    /// in one answer and as `claude-fable-5-2` in the next. So the name is
    /// looked for as a value, then as the full name one stands for, and an alias
    /// that is not listed is the newest model of that family.
    pub(super) fn model_in_use(&self, connection: &Connection, chosen: &str) -> ModelChoice {
        let mut choices = self.offered(connection);
        let claude = matches!(connection.kind, ConnectionKind::ClaudeAgent | ConnectionKind::ClaudeApi);
        let at = if chosen.is_empty() {
            (!choices.is_empty()).then_some(0)
        } else {
            // An alias listed for the same model as another (`opus` beside `default`) is offered once.
            let full = self.full_name(connection, chosen);
            let family = |choice: &ModelChoice| {
                let name = if choice.full.is_empty() { &choice.value } else { &choice.full };
                claude && !choice.earlier && model_parts(name).is_some_and(|(family, _)| family == chosen)
            };
            (choices.iter().position(|choice| choice.value == chosen))
                .or_else(|| choices.iter().position(|choice| choice.full == full))
                .or_else(|| choices.iter().position(family))
        };
        if let Some(at) = at {
            return choices.swap_remove(at);
        }
        let label = match chosen {
            "" => "Loading models…".to_owned(),
            _ if claude => unlisted_name(chosen),
            _ => chosen.to_owned(),
        };
        ModelChoice { value: chosen.to_owned(), label, ..ModelChoice::default() }
    }

    /// Takes what the account `connection` offers now into what is kept for the next start, and saves it
    /// when it says something new. An account that did not answer keeps what it offered before.
    pub fn keep_models(&mut self, connection: &str, actions: &mut Vec<Action>) {
        let Some(account) = self.config.connection(connection).filter(|account| account.kind.is_account()) else {
            return;
        };
        let offered: Vec<KnownModel> = self.model_choices(&account).into_iter().map(KnownModel::from).collect();
        if offered.is_empty() || self.known_models.get(connection) == Some(&offered) {
            return;
        }
        self.known_models.insert(connection.to_owned(), offered);
        let accounts: Vec<String> = self.config.all_connections().into_iter().map(|account| account.id).collect();
        self.known_models.retain(|id, _| accounts.contains(id));
        actions.push(Action::SaveModels(self.known_models.clone()));
    }

    /// The efforts to offer for `model`: what its provider says it takes.
    /// Anthropic's API does not say, and its models take the usual ones;
    /// elsewhere a model that lists none takes none.
    pub(super) fn effort_choices(kind: ConnectionKind, model: &ModelChoice) -> Vec<String> {
        if model.efforts.is_empty() && kind == ConnectionKind::ClaudeApi {
            EFFORTS.map(str::to_owned).into()
        } else {
            model.efforts.clone()
        }
    }

    /// The effort `model` thinks at: the one `chosen` if the model takes
    /// it, else the model's usual one. Empty for a model that takes none.
    pub(super) fn effort_in_use(kind: ConnectionKind, model: &ModelChoice, chosen: &str) -> String {
        let choices = Self::effort_choices(kind, model);
        let usual = default_effort(model);
        let offered = |effort: &str| choices.iter().any(|choice| choice == effort);
        if offered(chosen) {
            chosen.to_owned()
        } else if offered(usual) {
            usual.to_owned()
        } else {
            // Neither is offered: the middle of what is.
            choices.get(choices.len() / 2).cloned().unwrap_or_default()
        }
    }

    /// The models of `connection` as menu items, narrowed by `query`, with `chosen` marked.
    fn model_items(&self, connection: &Connection, chosen: &str, query: &str) -> Vec<Item> {
        let needle = query.trim().to_lowercase();
        let choices = self.model_choices(connection);
        let in_use = self.model_in_use(connection, chosen).value;
        let fits = |c: &ModelChoice| {
            needle.is_empty() || c.label.to_lowercase().contains(&needle) || c.value.to_lowercase().contains(&needle)
        };
        // Typed, the models that match are listed flat; otherwise the earlier versions wait under one row.
        let flat = !needle.is_empty();
        let (earlier, current): (Vec<ModelChoice>, Vec<ModelChoice>) =
            choices.into_iter().filter(fits).partition(|choice| choice.earlier && !flat);
        let item = |choice: ModelChoice| Item {
            selected: in_use == choice.value,
            value: choice.value,
            label: choice.label,
            detail: choice.detail,
            ..Item::default()
        };
        let mut items: Vec<Item> = current.into_iter().map(item).collect();
        if !earlier.is_empty() {
            items.push(Item {
                label: "More models".to_owned(),
                selected: earlier.iter().any(|choice| choice.value == in_use),
                more: earlier.into_iter().map(item).collect(),
                ..Item::default()
            });
        }
        if items.is_empty() && needle.is_empty() {
            let codex = self.codex.get(&connection.id).filter(|_| connection.kind == ConnectionKind::Codex);
            let acp = self.acp.get(&connection.id).filter(|_| connection.kind.is_acp());
            let tool = connection.kind.label();
            let note = match (codex, acp) {
                (Some(CodexAccount::Missing), _) => "Codex is not installed".to_owned(),
                (_, Some(AcpAccount::Missing)) => format!("{tool} is not installed"),
                (_, Some(AcpAccount::Ready(info))) if !info.signed_in => format!("{tool} is not signed in"),
                (Some(CodexAccount::Failed(why)), _) | (_, Some(AcpAccount::Failed(why))) => {
                    format!("The models could not be listed: {why}")
                }
                _ => match (connection.kind, self.claude.get(&connection.id), self.models.get(&connection.id)) {
                    (ConnectionKind::ClaudeAgent, Some(Account::Missing), _) => {
                        "Claude Code is not installed".to_owned()
                    }
                    (ConnectionKind::ClaudeAgent, Some(Account::Failed(why)), _)
                    | (_, _, Some(Models::Failed(why))) => format!("The models could not be listed: {why}"),
                    _ => "Loading the models…".to_owned(),
                },
            };
            items.push(Item { label: note, inert: true, ..Item::default() });
        }
        // Any model can be named, listed or not.
        let typed = query.trim();
        if !typed.is_empty() && !items.iter().any(|item| item.value == typed) {
            items.insert(
                0,
                Item {
                    value: typed.to_owned(),
                    label: format!("Use \u{201c}{typed}\u{201d}"),
                    detail: "A model id of your own".to_owned(),
                    ..Item::default()
                },
            );
        }
        items
    }

    /// Every provider as a menu item, with `chosen` marked.
    fn provider_items(&self, chosen: &str) -> Vec<Item> {
        self.config
            .all_connections()
            .iter()
            .map(|connection| Item {
                value: connection.id.clone(),
                provider: Some(connection.clone()),
                label: connection.name.clone(),
                detail: self.provider_detail(connection),
                selected: connection.id == chosen,
                ..Item::default()
            })
            .collect()
    }

    /// The agent editor, when it is open.
    fn form(&self) -> Option<&super::agent_form::AgentForm> {
        match &self.modal {
            Some(Modal::Agent(form)) => Some(form),
            _ => None,
        }
    }

    /// The choices of `menu`, narrowed by `query`.
    fn menu_items(&self, menu: Menu, query: &str) -> Vec<Item> {
        let form = self.form();
        match menu {
            Menu::Model => self
                .agent_in_use()
                .and_then(|agent| Some((self.connection(&agent)?, agent)))
                .map(|(connection, agent)| self.model_items(&connection, &agent.model, query))
                .unwrap_or_default(),
            Menu::Provider => {
                let in_use = self.agent_in_use().map(|agent| agent.connection).unwrap_or_default();
                let mut items = self.provider_items(&in_use);
                items.push(Item {
                    value: "manage".to_owned(),
                    glyph: Some(icon::SETTINGS),
                    label: "Manage providers…".to_owned(),
                    apart: true,
                    ..Item::default()
                });
                items
            }
            Menu::Provided(index) => {
                let all = self.config.all_connections();
                let Some(connection) = all.get(index) else { return Vec::new() };
                let account = connection.kind.is_account();
                let item = |value: &str, glyph: char, label: &str, detail: &str| Item {
                    value: value.to_owned(),
                    glyph: Some(glyph),
                    label: label.to_owned(),
                    detail: detail.to_owned(),
                    ..Item::default()
                };
                let mut items = vec![item("rename", icon::PEN, "Rename", "")];
                if account {
                    items.push(item("check", icon::REFRESH, "Check again", ""));
                }
                let kept = if account { "You stay signed in to it" } else { "Its key is forgotten" };
                items.push(Item { apart: true, ..item("remove", icon::TRASH, "Remove from AtroxaBot", kept) });
                items
            }
            Menu::FormProvider => self.provider_items(form.map_or("", |form| form.connection.as_str())),
            Menu::Folder => {
                let current = self.origin_in_use();
                let mut items: Vec<Item> = self
                    .config
                    .recent_folders
                    .iter()
                    .map(|folder| Item {
                        value: folder.clone(),
                        glyph: Some(icon::FOLDER),
                        label: folder_label(folder).to_owned(),
                        detail: folder.clone(),
                        private: true,
                        selected: *folder == current,
                        ..Item::default()
                    })
                    .collect();
                items.push(Item {
                    value: "choose".to_owned(),
                    glyph: Some(icon::PLUS),
                    label: "Choose a folder…".to_owned(),
                    apart: !items.is_empty(),
                    ..Item::default()
                });
                // Whether the session works there in a worktree of its own: its to choose until it is made.
                let detail = match (self.worktree_in_use(), self.worktree_open()) {
                    (Some(worktree), _) => format!("On {}, from {}", worktree.branch, worktree.base),
                    (None, true) => "A branch and a checkout of its own, cleaned up once merged".to_owned(),
                    (None, false) => "Chosen when a session starts".to_owned(),
                };
                // A lead changes nothing itself: the sessions it starts get the worktrees.
                if self.on_lead() {
                    return items;
                }
                items.push(Item {
                    value: "worktree".to_owned(),
                    glyph: Some(icon::BRANCH),
                    label: "Work in a worktree".to_owned(),
                    detail,
                    inert: !self.worktree_open(),
                    apart: true,
                    switch: Some(self.wants_worktree()),
                    ..Item::default()
                });
                items
            }
            Menu::Branch => {
                let Some(status) = &self.git.status else { return Vec::new() };
                let waits = |name: &String| {
                    let own = (*name == status.branch && status.remote).then_some(status.ahead);
                    let other = || status.elsewhere.iter().find(|(branch, _)| branch == name).map(|(_, count)| *count);
                    own.or_else(other).filter(|count| *count > 0)
                };
                let branch = |name: &String| Item {
                    value: name.clone(),
                    glyph: Some(icon::BRANCH),
                    label: name.clone(),
                    detail: waits(name).map(|count| format!("{count} to push")).unwrap_or_default(),
                    selected: *name == status.branch,
                    ..Item::default()
                };
                status.branches.iter().map(branch).collect()
            }
            Menu::FormAutonomy => {
                let connection = form.and_then(|form| self.config.connection(&form.connection));
                let level = |level: Autonomy| Item {
                    value: level.label().to_owned(),
                    glyph: Some(autonomy_glyph(level)),
                    label: level.label().to_owned(),
                    detail: autonomy_hint(level, connection.as_ref()).to_owned(),
                    selected: form.is_some_and(|form| form.autonomy == level),
                    ..Item::default()
                };
                Autonomy::ALL.into_iter().map(level).collect()
            }
            Menu::FormVoice => VOICES
                .iter()
                .map(|(value, label)| Item {
                    value: (*value).to_owned(),
                    label: (*label).to_owned(),
                    selected: form.is_some_and(|form| form.voice == *value),
                    ..Item::default()
                })
                .collect(),
            Menu::Close => {
                let current = CloseAction::from_key(self.config.close.as_deref());
                let action = |&action: &CloseAction| Item {
                    value: action.key().to_owned(),
                    label: action.label().to_owned(),
                    detail: action.detail().to_owned(),
                    selected: action == current,
                    ..Item::default()
                };
                CloseAction::offered().iter().map(action).collect()
            }
            Menu::WorktreeIdle => {
                let current = super::worktrees::idle_choice(self.config.worktree_idle.as_deref()).0;
                let choice = |(key, label, detail): (&str, &str, &str)| Item {
                    value: key.to_owned(),
                    label: label.to_owned(),
                    detail: detail.to_owned(),
                    selected: key == current,
                    ..Item::default()
                };
                super::worktrees::IDLE.into_iter().map(choice).collect()
            }
            Menu::OutOfLimits => {
                let current = self.out_of_limits();
                let choice = |choice: OutOfLimits| Item {
                    value: choice.key().to_owned(),
                    label: choice.label().to_owned(),
                    detail: choice.detail().to_owned(),
                    selected: choice == current,
                    ..Item::default()
                };
                OutOfLimits::ALL.into_iter().map(choice).collect()
            }
            Menu::NotifyWhen => {
                let current = When::from_key(self.config.notifications.when.as_deref());
                let choice = |when: When| Item {
                    value: when.key().to_owned(),
                    label: when.label().to_owned(),
                    detail: when.detail().to_owned(),
                    selected: when == current,
                    ..Item::default()
                };
                When::ALL.into_iter().map(choice).collect()
            }
            Menu::LeadAtOnce => {
                let current = self.at_once();
                let choice = |count: u32| Item {
                    value: count.to_string(),
                    label: count.to_string(),
                    selected: count == current,
                    ..Item::default()
                };
                (1..=super::lead::MOST_AT_ONCE).map(choice).collect()
            }
            Menu::CoresFree => {
                let current = self.cores_free();
                let choice = |free: usize| Item {
                    value: free.to_string(),
                    label: self.cores_label(free),
                    selected: free == current,
                    ..Item::default()
                };
                [0].into_iter().chain(cores::choices(self.cores)).map(choice).collect()
            }
            Menu::NotifyLonger => {
                let current = self.config.notifications.longer_than;
                let choice = |&(seconds, label): &(u32, &str)| Item {
                    value: seconds.to_string(),
                    label: label.to_owned(),
                    selected: seconds == current,
                    ..Item::default()
                };
                notice::LENGTHS.iter().map(choice).collect()
            }
            Menu::SpeechLanguage => {
                let current = self.config.speech.language.as_str();
                let choice = |(code, name): (&str, &str)| Item {
                    value: code.to_owned(),
                    label: name.to_owned(),
                    selected: code == current,
                    ..Item::default()
                };
                atroxabot_core::speech::languages().into_iter().map(choice).collect()
            }
            Menu::Microphone => {
                let current = self.config.voice.input_device.as_str();
                let system = Item {
                    label: "The system's".to_owned(),
                    detail: "Whichever your system uses right now".to_owned(),
                    selected: current.is_empty(),
                    ..Item::default()
                };
                let named = |name: &String| Item {
                    value: name.clone(),
                    label: name.clone(),
                    selected: name == current,
                    ..Item::default()
                };
                let mut items: Vec<Item> =
                    std::iter::once(system).chain(self.speech.microphones.iter().map(named)).collect();
                // One that is not plugged in right now stays the choice it was.
                if !current.is_empty() && !self.speech.microphones.iter().any(|name| name == current) {
                    items.push(Item {
                        value: current.to_owned(),
                        label: current.to_owned(),
                        detail: "Not connected".to_owned(),
                        selected: true,
                        ..Item::default()
                    });
                }
                items
            }
            Menu::TidyProvider => {
                let current = self.config.speech.tidy.as_str();
                let nobody = Item {
                    label: "Nobody".to_owned(),
                    detail: "What you say stays on this computer".to_owned(),
                    selected: !self.config.connections.iter().any(|c| c.id == current && tidy::can_tidy(c)),
                    ..Item::default()
                };
                let provider = |connection: &Connection| Item {
                    value: connection.id.clone(),
                    label: connection.name.clone(),
                    provider: Some(connection.clone()),
                    selected: connection.id == current,
                    ..Item::default()
                };
                let able = self.config.connections.iter().filter(|connection| tidy::can_tidy(connection));
                std::iter::once(nobody).chain(able.map(provider)).collect()
            }
            Menu::TidyModel => {
                let Some(connection) = self.config.connection(&self.config.speech.tidy) else { return Vec::new() };
                let chosen = &self.config.speech.tidy_model;
                let model = if chosen.is_empty() { self.quick_model(&connection) } else { chosen.clone() };
                let mut items = self.model_items(&connection, &model, "");
                // Which one is in use is said by what was chosen here, not by what a session would take.
                for item in &mut items {
                    item.selected = !item.inert && item.more.is_empty() && item.value == model;
                    item.more.iter_mut().for_each(|more| more.selected = more.value == model);
                }
                items
            }
            Menu::SpeechKeep => {
                let current = self.config.speech.keep;
                let choice = |&(minutes, label): &(u32, &str)| Item {
                    value: minutes.to_string(),
                    label: label.to_owned(),
                    selected: minutes == current,
                    ..Item::default()
                };
                super::voice::KEPT.iter().map(choice).collect()
            }
            Menu::SpeechHistory => {
                let current = self.config.speech.history;
                let choice = |&(days, label): &(u32, &str)| Item {
                    value: days.to_string(),
                    label: label.to_owned(),
                    selected: days == current,
                    ..Item::default()
                };
                super::voice::REMEMBERED.iter().map(choice).collect()
            }
            Menu::SpeechQuiet => {
                let current = self.config.speech.quiet;
                let choice = |(at, quiet): (usize, &Quiet)| Item {
                    value: at.to_string(),
                    label: quiet.label().to_owned(),
                    selected: *quiet == current,
                    ..Item::default()
                };
                Quiet::ALL.iter().enumerate().map(choice).collect()
            }
        }
    }

    /// What can be chosen from `menu`, for the tests.
    #[cfg(test)]
    pub(super) fn values_of(&self, menu: Menu) -> Vec<String> {
        self.menu_items(menu, "").into_iter().map(|item| item.value).collect()
    }

    /// The value of the default model of the provider `connection`, if its models are known.
    fn default_model(&self, connection: &str) -> Option<String> {
        let connection = self.config.connection(connection)?;
        self.model_choices(&connection).into_iter().next().map(|choice| choice.value)
    }

    /// Applies a choice.
    pub(super) fn choose(&mut self, menu: Menu, value: &str, actions: &mut Vec<Action>) {
        let list = self.menu.take();
        match menu {
            // A switch: flipped, with the list left open to show it.
            Menu::Folder if value == "worktree" => {
                self.toggle_worktree(actions);
                self.menu = list;
            }
            Menu::Model => {
                let Some(mut agent) = self.agent_in_use() else { return };
                // The provider's default is not pinned: it stays the default when that changes.
                let default = self.default_model(&agent.connection);
                let model = if default.as_deref() == Some(value) { String::new() } else { value.to_owned() };
                if model != agent.model {
                    // The effort chosen stays: a model that does not take it thinks at its
                    // usual one (`effort_in_use`), and it comes back with a model that does.
                    agent.model = model;
                    self.choose_thinking(agent, actions);
                }
            }
            Menu::Provider if value == "manage" => {
                self.modal = Some(Modal::Settings(Box::new(Settings::new(Tab::Providers))));
            }
            Menu::Provider => self.swap_provider(value, actions),
            Menu::Provided(index) => {
                let Some(connection) = self.config.all_connections().into_iter().nth(index) else { return };
                match value {
                    "rename" => {
                        if let Some(Modal::Settings(settings)) = &mut self.modal {
                            settings.rename(&connection.id, &connection.name);
                        }
                    }
                    "check" => self.read_anew(&connection, actions),
                    _ => {
                        self.drop_provider(&connection);
                        actions.push(Action::SaveConfig);
                    }
                }
            }
            Menu::Folder if value == "choose" => actions.push(Action::PickFolder),
            Menu::Folder => self.set_folder(value, actions),
            Menu::FormProvider => {
                if let Some(connection) = self.config.connection(value) {
                    self.want_models(&connection, actions);
                }
                if let Some(Modal::Agent(form)) = &mut self.modal {
                    value.clone_into(&mut form.connection);
                }
            }
            Menu::Branch => self.switch_branch(value, actions),
            Menu::FormAutonomy => {
                if let (Some(Modal::Agent(form)), Some(level)) =
                    (&mut self.modal, Autonomy::ALL.into_iter().find(|level| level.label() == value))
                {
                    form.autonomy = level;
                }
            }
            Menu::FormVoice => {
                if let Some(Modal::Agent(form)) = &mut self.modal {
                    value.clone_into(&mut form.voice);
                }
            }
            Menu::Close => {
                if self.config.close.as_deref() != Some(value) {
                    self.config.close = Some(value.to_owned());
                    actions.push(Action::SaveConfig);
                }
            }
            Menu::OutOfLimits => {
                if self.config.out_of_limits.as_deref() != Some(value) {
                    self.config.out_of_limits = Some(value.to_owned());
                    actions.push(Action::SaveConfig);
                }
            }
            Menu::NotifyWhen => {
                // The default leaves no trace in the file.
                let chosen = Some(value).filter(|key| *key != When::Away.key()).map(str::to_owned);
                if self.config.notifications.when != chosen {
                    self.config.notifications.when = chosen;
                    actions.push(Action::SaveConfig);
                }
            }
            Menu::LeadAtOnce => {
                if let Ok(count) = value.parse::<u32>()
                    && self.at_once() != count
                {
                    self.config.lead_at_once = Some(count);
                    actions.push(Action::SaveConfig);
                }
            }
            Menu::CoresFree => {
                if let Ok(free) = value.parse::<u32>()
                    && self.config.cores_free != free
                {
                    self.config.cores_free = free;
                    actions.push(Action::SaveConfig);
                }
            }
            Menu::NotifyLonger => {
                if let Ok(seconds) = value.parse::<u32>()
                    && self.config.notifications.longer_than != seconds
                {
                    self.config.notifications.longer_than = seconds;
                    actions.push(Action::SaveConfig);
                }
            }
            Menu::WorktreeIdle => {
                if self.config.worktree_idle.as_deref() != Some(value) {
                    self.config.worktree_idle = Some(value.to_owned());
                    actions.push(Action::SaveConfig);
                    // A shorter wait may have some go right now.
                    self.sweep_worktrees(actions);
                }
            }
            Menu::SpeechLanguage => {
                if self.config.speech.language != value {
                    self.speak_language(value, actions);
                }
            }
            Menu::Microphone => {
                if self.config.voice.input_device != value {
                    value.clone_into(&mut self.config.voice.input_device);
                    actions.push(Action::SaveConfig);
                }
            }
            Menu::TidyProvider => {
                if self.config.speech.tidy != value {
                    value.clone_into(&mut self.config.speech.tidy);
                    // Its quick model, until another is chosen: named only once its models are known.
                    self.config.speech.tidy_model.clear();
                    if let Some(connection) = self.config.connection(value) {
                        self.want_models(&connection, actions);
                    }
                    actions.push(Action::SaveConfig);
                }
            }
            Menu::TidyModel => {
                if self.config.speech.tidy_model != value {
                    value.clone_into(&mut self.config.speech.tidy_model);
                    actions.push(Action::SaveConfig);
                }
            }
            Menu::SpeechKeep => {
                if let Ok(minutes) = value.parse::<u32>()
                    && self.config.speech.keep != minutes
                {
                    self.config.speech.keep = minutes;
                    actions.push(Action::SaveConfig);
                }
            }
            Menu::SpeechHistory => {
                if let Ok(days) = value.parse::<u32>()
                    && self.config.speech.history != days
                {
                    self.config.speech.history = days;
                    // What is older than that goes now.
                    self.speech.said.forget(days);
                    actions.push(Action::Speech(Speak::Keep(String::new(), days)));
                    actions.push(Action::SaveConfig);
                }
            }
            Menu::SpeechQuiet => {
                let chosen = value.parse::<usize>().ok().and_then(|at| Quiet::ALL.get(at));
                if let Some(quiet) = chosen.filter(|quiet| **quiet != self.config.speech.quiet) {
                    self.config.speech.quiet = *quiet;
                    actions.push(Action::SaveConfig);
                }
            }
        }
    }

    /// One row of a list, drawn in `row` within `within`: its mark, label and detail, and what it wears at its
    /// right (a chevron for a row that opens more, a check for the choice in use, a switch). Returns whether
    /// the mouse is on it.
    fn draw_item(&self, p: &mut Painter, ui: &mut Ui, row: Rect, item: &Item, within: Rect) -> bool {
        let t = p.theme;
        let hovered = !item.inert && !ui.held && row.contains(ui.mouse) && within.contains(ui.mouse);
        if hovered || item.selected {
            p.rect(row, if hovered { t.hover } else { fade(t.hover, 0.6) }, theme::RADIUS_SM);
        }
        let mut left = row.x + 10.0;
        let ink = if item.inert { t.text_faint } else { t.text_muted };
        if let Some(provider) = &item.provider {
            self.provider_mark(p, provider, (left + 8.0, row.y + row.h * 0.5), 16.0, ink);
            left += 26.0;
        } else if let Some(glyph) = item.glyph {
            icon::draw(p, glyph, (left + 8.0, row.y + row.h * 0.5), 15.0, ink);
            left += 26.0;
        }
        let room = row.right() - if item.switch.is_some() { 58.0 } else { 34.0 } - left;
        let mut label = p.layout(&item.label, theme::SMALL, None);
        label.truncate(p.fonts, room);
        let color = if item.inert { t.text_faint } else { t.text };
        if item.private && self.config.streamer && !hovered && !item.selected {
            veiled(p, &label, (left, row.y + (row.h - label.height()) * 0.5), color);
        } else if item.detail.is_empty() {
            p.text(&label, left, row.y + (row.h - label.height()) * 0.5, color);
        } else {
            p.text(&label, left, row.y + 6.0, color);
            let mut detail = p.layout(&item.detail, theme::TINY, None);
            detail.truncate(p.fonts, room);
            p.text(&detail, left, row.y + 25.0, t.text_faint);
        }
        if !item.more.is_empty() {
            icon::draw(p, icon::CHEVRON_RIGHT, (row.right() - 16.0, row.y + row.h * 0.5), 14.0, t.text_muted);
        } else if item.selected {
            icon::draw(p, icon::CHECK, (row.right() - 16.0, row.y + row.h * 0.5), 14.0, t.text);
        }
        if let Some(on) = item.switch {
            // The row is what is clicked; the switch only shows how it stands.
            let _ = toggle(p, ui, (row.right() - 48.0, row.y + (row.h - 22.0) * 0.5), on, &item.value);
        }
        hovered
    }

    /// Draws the open list over everything and handles its clicks.
    #[expect(clippy::many_single_char_names, reason = "p, t, x, y and w are the drawing code's names everywhere")]
    pub(super) fn draw_menu(&mut self, p: &mut Painter, ui: &mut Ui, actions: &mut Vec<Action>) {
        let t = p.theme;
        let Some(state) = &self.menu else { return };
        let (menu, anchor) = (state.menu, state.anchor);
        let mut scroll = state.scroll;
        let mut flyout_open = state.flyout_open;
        let mut flyout_scroll = state.flyout_scroll;
        let mut flyout_from = state.flyout_from;
        let mut more_row: Option<Rect> = None;
        let mut flyout_rect: Option<Rect> = None;
        let items = self.menu_items(menu, state.query.text());
        let listed: usize = items.iter().map(|item| 1 + item.more.len()).sum();
        let searchable = menu.typed() && (listed > 7 || !state.query.text().is_empty() || state.query.heard.is_some());
        // The composer's model list also sets the effort, at its foot.
        let thinking = match (menu, self.agent_in_use()) {
            (Menu::Model, Some(agent)) => self.connection(&agent).map(|connection| {
                let model = self.model_in_use(&connection, &agent.model);
                let in_use = Self::effort_in_use(connection.kind, &model, &agent.effort);
                (Self::effort_choices(connection.kind, &model), in_use)
            }),
            _ => None,
        };
        let (efforts, effort_in_use) = thinking.unwrap_or_default();
        let row_h =
            |item: &Item| (if item.detail.is_empty() { 34.0 } else { 48.0 }) + if item.apart { 9.0 } else { 0.0 };
        let content: f32 = items.iter().map(row_h).sum();
        let search_h = if searchable { 44.0 } else { 0.0 };
        let foot_h = if efforts.is_empty() { 0.0 } else { 78.0 };
        let width = match menu {
            Menu::Model => 452.0,
            Menu::Folder => 400.0,
            Menu::Provider => 340.0,
            Menu::FormAutonomy => anchor.w.max(460.0),
            Menu::Close | Menu::WorktreeIdle | Menu::NotifyWhen | Menu::Microphone | Menu::TidyProvider => {
                anchor.w.max(360.0)
            }
            Menu::TidyModel => anchor.w.max(400.0),
            Menu::OutOfLimits => anchor.w.max(420.0),
            _ => anchor.w.max(260.0),
        };
        let view = p.clip();
        let room = if menu.below() { view.bottom() - anchor.bottom() - 16.0 } else { anchor.y - view.y - 16.0 };
        let height = (content + search_h + foot_h + 12.0).min(440.0).min(room.max(120.0));
        // A list wider than a button at a page's right edge ends where the button does.
        let at_the_right = matches!(
            menu,
            Menu::Close
                | Menu::Provided(_)
                | Menu::WorktreeIdle
                | Menu::OutOfLimits
                | Menu::LeadAtOnce
                | Menu::CoresFree
                | Menu::NotifyWhen
                | Menu::NotifyLonger
                | Menu::SpeechLanguage
                | Menu::Microphone
                | Menu::TidyProvider
                | Menu::TidyModel
                | Menu::SpeechKeep
                | Menu::SpeechHistory
                | Menu::SpeechQuiet
        );
        let start = if at_the_right { anchor.right() + 6.0 - width } else { anchor.x };
        let x = start.min(view.right() - width - 12.0).max(view.x + 12.0);
        let y = if menu.below() { anchor.bottom() + 6.0 } else { anchor.y - 8.0 - height };
        let rect = Rect::new(x, y, width, height);
        let appear = ui.appear(id(("menu", menu)));
        p.shadow(Rect::new(rect.x, rect.y + 8.0, rect.w, rect.h), fade(t.shadow, appear), theme::RADIUS, 28.0);
        p.bordered(rect, t.surface, theme::RADIUS, 1.0, t.border_strong);

        let mut picked = None;
        if searchable {
            let field = Rect::new(rect.x + 6.0, rect.y + 6.0, rect.w - 12.0, 32.0);
            icon::draw(p, icon::SEARCH, (field.x + 16.0, field.y + 16.0), 14.0, t.text_faint);
            let query = &state.query;
            if query.shown().is_empty() {
                let hint = query.heard.as_ref().map_or("Search, or type a model id", |heard| heard.hint);
                p.label(hint, theme::SMALL, field.x + 32.0, field.y + 7.0, t.text_faint);
            } else {
                let words = query.lay_out(p, theme::SMALL, None);
                query.draw_text(p, &words, (field.x + 32.0, field.y + 7.0));
                if ui.caret_visible() {
                    let w = words.width();
                    p.rect(Rect::new(field.x + 33.0 + w, field.y + 8.0, 1.5, 16.0), t.mark, 0.0);
                }
            }
            if let Some(heard) = &query.heard {
                let w = crate::heard::ROOM - 10.0;
                heard.draw(p, ui, Rect::new(field.right() - w - 6.0, field.y + 3.0, w, 26.0));
            }
            p.rect(Rect::new(rect.x, field.bottom() + 5.0, rect.w, 1.0), t.border, 0.0);
        }
        let list = Rect::new(rect.x, rect.y + search_h + 6.0, rect.w, rect.h - search_h - foot_h - 12.0);
        let offset = scroll.update(ui, rect.contains(ui.mouse));
        let clip = p.push_clip(list);
        let mut y = list.y - offset;
        for item in &items {
            if item.apart {
                p.rect(Rect::new(rect.x + 10.0, y + 4.0, rect.w - 20.0, 1.0), t.border, 0.0);
                y += 9.0;
            }
            let h = row_h(item) - if item.apart { 9.0 } else { 0.0 };
            let row = Rect::new(rect.x + 6.0, y, rect.w - 12.0, h - 2.0);
            y += h;
            if row.bottom() < list.y || row.y > list.bottom() {
                continue;
            }
            if !item.more.is_empty() {
                more_row = Some(row);
            }
            let hovered = self.draw_item(p, ui, row, item, list);
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if !item.more.is_empty() {
                    flyout_open = true;
                } else if ui.released {
                    picked = Some(item.value.clone());
                }
            }
        }
        p.set_clip(clip);
        scroll.finish(ui, content, list.h);
        scroll.bar(p, ui, list, content);
        // The earlier models open to the right of their `More models` row.
        let group = items.iter().find(|item| !item.more.is_empty());
        if let (true, Some(row), Some(group)) = (flyout_open, more_row, group) {
            let listed_h: f32 = group.more.iter().map(row_h).sum();
            let width = 280.0;
            let height = (listed_h + 12.0).min(440.0).min(view.h - 24.0);
            let fits_right = rect.right() + 6.0 + width <= view.right() - 12.0;
            let x = if fits_right { rect.right() + 6.0 } else { rect.x - 6.0 - width };
            let y = (row.y - 8.0).min(view.bottom() - height - 12.0).max(view.y + 12.0);
            let fly = Rect::new(x, y, width, height);
            flyout_rect = Some(fly);
            p.shadow(Rect::new(fly.x, fly.y + 8.0, fly.w, fly.h), t.shadow, theme::RADIUS, 28.0);
            p.bordered(fly, t.surface, theme::RADIUS, 1.0, t.border_strong);
            let fly_list = Rect::new(fly.x, fly.y + 6.0, fly.w, fly.h - 12.0);
            let offset = flyout_scroll.update(ui, fly.contains(ui.mouse));
            let clip = p.push_clip(fly_list);
            let mut y = fly_list.y - offset;
            for choice in &group.more {
                let h = row_h(choice);
                let row = Rect::new(fly_list.x + 6.0, y, fly_list.w - 12.0, h - 2.0);
                y += h;
                if row.bottom() < fly_list.y || row.y > fly_list.bottom() {
                    continue;
                }
                if self.draw_item(p, ui, row, choice, fly_list) {
                    ui.cursor = CursorIcon::Pointer;
                    if ui.released {
                        picked = Some(choice.value.clone());
                    }
                }
            }
            p.set_clip(clip);
            flyout_scroll.finish(ui, listed_h, fly_list.h);
            flyout_scroll.bar(p, ui, fly_list, listed_h);
        }

        // Effort: how hard the model thinks, as a row of pills under its list.
        let mut effort = None;
        if !efforts.is_empty() {
            let top = rect.bottom() - foot_h;
            p.rect(Rect::new(rect.x, top, rect.w, 1.0), t.border, 0.0);
            p.label("Effort", theme::CAPTION, rect.x + 14.0, top + 11.0, t.text_muted);
            let mut x = rect.x + 12.0;
            for level in efforts {
                let label = effort_label(&level);
                let w = p.layout(label, theme::SMALL, None).width() + 22.0;
                if x + w > rect.right() - 8.0 {
                    break;
                }
                if chip(p, ui, Rect::new(x, top + 36.0, w, 28.0), label, effort_in_use == level) {
                    effort = Some(level);
                }
                x += w + 6.0;
            }
        }

        // The earlier models stay open while the mouse is on their row, on them, or on the way between.
        // The row reaches across the list's edge to them, and the mouse may cut across other rows on its way.
        let on_row = more_row.is_some_and(|row| {
            let bridged = match flyout_rect {
                Some(fly) if fly.x > row.x => Rect::new(row.x, row.y, fly.x - row.x, row.h),
                Some(fly) => Rect::new(fly.right(), row.y, row.right() - fly.right(), row.h),
                None => Rect::new(row.x, row.y, rect.right() - row.x, row.h),
            };
            bridged.contains(ui.mouse) && list.contains(ui.mouse)
        });
        let near = flyout_rect.is_some_and(|fly| Rect::new(fly.x - 8.0, fly.y, fly.w + 16.0, fly.h).contains(ui.mouse));
        let on_the_way = match (flyout_from, flyout_rect) {
            (Some(from), Some(fly)) => heading_to(from, fly, ui.mouse),
            _ => false,
        };
        if on_row {
            flyout_from = Some(ui.mouse);
        } else if !on_the_way {
            flyout_from = None;
        }
        if !on_row && !near && !on_the_way && !ui.held {
            flyout_open = false;
        }
        // A click anywhere else puts it away.
        // Letting go of its scroll bar outside it keeps it open.
        let outside = ui.released
            && !ui.held
            && !rect.contains(ui.mouse)
            && !anchor.contains(ui.mouse)
            && !flyout_rect.is_some_and(|fly| fly.contains(ui.mouse));
        if let Some(state) = &mut self.menu {
            (state.rect, state.scroll) = (rect, scroll);
            (state.flyout_open, state.flyout_scroll, state.flyout_from) = (flyout_open, flyout_scroll, flyout_from);
            state.flyout = flyout_rect;
        }
        if let Some(level) = effort {
            // An effort is most often the only thing changed: picking one puts the list away.
            self.menu = None;
            if let Some(mut agent) = self.agent_in_use().filter(|agent| agent.effort != level) {
                agent.effort = level;
                self.choose_thinking(agent, actions);
            }
        } else if let Some(value) = picked {
            self.choose(menu, &value, actions);
        } else if outside {
            self.menu = None;
        }
    }

    /// A key while a list is open: Esc closes it, Enter takes the first
    /// choice, and typing narrows the models.
    pub(super) fn menu_key(
        &mut self,
        event: &KeyEvent,
        mods: ModifiersState,
        clipboard: &mut Option<Clipboard>,
        actions: &mut Vec<Action>,
    ) {
        let Some(state) = &mut self.menu else { return };
        let menu = state.menu;
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => self.menu = None,
            Key::Named(NamedKey::Enter) => {
                let query = state.query.text().to_owned();
                let first = self
                    .menu_items(menu, &query)
                    .into_iter()
                    .find(|item| !item.inert && item.more.is_empty())
                    .map(|item| item.value);
                match first {
                    // With nothing typed, Enter just closes a list of models.
                    Some(value) if !query.trim().is_empty() || !menu.typed() => self.choose(menu, &value, actions),
                    _ => self.menu = None,
                }
            }
            _ if menu.typed() => {
                edit_key(&mut state.query, event, mods, clipboard);
                state.narrowed();
            }
            _ => {}
        }
    }
}

/// The family and version of a Claude model id: `claude-opus-5-5` is
/// `("opus", [5, 5])`. `None` for an id that is not shaped like one.
fn model_parts(id: &str) -> Option<(&str, Vec<u32>)> {
    let mut parts = id.strip_prefix("claude-")?.split('-');
    let family = parts.next().filter(|family| !family.is_empty() && family.chars().all(char::is_alphabetic))?;
    // Version numbers follow; a date stamp (or anything else) ends them.
    let version = parts.map_while(|part| part.parse::<u32>().ok().filter(|_| part.len() <= 2)).collect();
    Some((family, version))
}

/// A Claude model's name from its id: `claude-opus-5-5` is "Opus 5.5".
/// `None` for an id that is not shaped like one.
fn model_name(id: &str) -> Option<String> {
    let (family, version) = model_parts(id)?;
    let mut name: String = family.chars().take(1).flat_map(char::to_uppercase).chain(family.chars().skip(1)).collect();
    if !version.is_empty() {
        let version: Vec<String> = version.iter().map(u32::to_string).collect();
        name.push(' ');
        name.push_str(&version.join("."));
    }
    Some(name)
}

/// What a Claude model nothing is known of is called: by its id, or by its alias (`fable` is "Fable").
fn unlisted_name(chosen: &str) -> String {
    model_name(chosen).unwrap_or_else(|| {
        let alias = !chosen.is_empty() && chosen.chars().all(|c| c.is_ascii_lowercase());
        if alias { chosen[..1].to_ascii_uppercase() + &chosen[1..] } else { chosen.to_owned() }
    })
}

impl From<&KnownModel> for ModelChoice {
    fn from(known: &KnownModel) -> Self {
        Self {
            value: known.value.clone(),
            full: known.full.clone(),
            label: known.name.clone(),
            detail: String::new(),
            efforts: known.efforts.clone(),
            usual: known.usual.clone(),
            earlier: known.earlier,
        }
    }
}

impl From<ModelChoice> for KnownModel {
    fn from(choice: ModelChoice) -> Self {
        let full = if choice.full == choice.value { String::new() } else { choice.full };
        let ModelChoice { value, label, efforts, usual, earlier, .. } = choice;
        Self { value, full, name: label, efforts, usual, earlier }
    }
}

/// The last part of a folder's path: what it is called.
pub(super) fn folder_name(folder: &str) -> &str {
    let trimmed = folder.trim_end_matches(['/', '\\']);
    let name = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    if name.is_empty() { folder } else { name }
}

/// Whether `mouse` is on the way from `from` (where it last was on a row
/// that opens choices beside it) to those choices at `fly`: inside the
/// triangle between that point and the near edge of the choices.
fn heading_to(from: (f32, f32), fly: Rect, mouse: (f32, f32)) -> bool {
    let edge = if fly.x >= from.0 { fly.x } else { fly.right() };
    let (a, b, c) = (from, (edge, fly.y - 8.0), (edge, fly.bottom() + 8.0));
    let side = |p: (f32, f32), q: (f32, f32), r: (f32, f32)| (q.0 - p.0) * (r.1 - p.1) - (q.1 - p.1) * (r.0 - p.0);
    let (d1, d2, d3) = (side(a, b, mouse), side(b, c, mouse), side(c, a, mouse));
    let negative = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let positive = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(negative && positive)
}

#[cfg(test)]
mod tests {
    use atroxabot_core::{Agent, AgentEvent, ClaudeInfo, ClaudeModel, Config, Model};

    use super::*;

    #[test]
    fn the_way_to_the_flyout_keeps_it_open() {
        let fly = Rect::new(500.0, 100.0, 280.0, 300.0);
        let from = (400.0, 120.0);
        // Straight across, and slanting down to a choice far below.
        assert!(heading_to(from, fly, (450.0, 121.0)));
        assert!(heading_to(from, fly, (480.0, 300.0)));
        // Back the other way, or off down the list it hangs from.
        assert!(!heading_to(from, fly, (380.0, 120.0)));
        assert!(!heading_to(from, fly, (410.0, 300.0)));
        // Choices opened to the left.
        let left = Rect::new(60.0, 100.0, 280.0, 300.0);
        assert!(heading_to(from, left, (360.0, 200.0)));
        assert!(!heading_to(from, left, (420.0, 200.0)));
    }

    #[test]
    fn cores_are_kept_free_only_when_chosen_and_never_all_of_them() {
        let mut shell = Shell::new(Config::default(), Vec::new(), Vec::new());
        let mut actions = Vec::new();
        shell.cores = 8;
        let labels = |shell: &Shell| {
            let items = shell.menu_items(Menu::CoresFree, "");
            let chosen = items.iter().find(|item| item.selected).map(|item| item.label.clone());
            (items.len(), chosen.unwrap_or_default())
        };
        assert_eq!((shell.cores_free(), labels(&shell)), (0, (8, "Off".to_owned())));
        shell.choose(Menu::CoresFree, "2", &mut actions);
        assert_eq!((shell.cores_free(), labels(&shell)), (2, (8, "2 of 8".to_owned())));
        assert!(matches!(actions[..], [Action::SaveConfig]));
        // The settings of a bigger computer, and a system that cannot do it.
        shell.config.cores_free = u32::MAX;
        assert_eq!((shell.cores_free(), labels(&shell)), (7, (8, "7 of 8".to_owned())));
        shell.cores = 0;
        assert_eq!(shell.cores_free(), 0);
    }

    #[test]
    fn the_notification_choices_are_kept_and_the_defaults_leave_no_trace() {
        let mut shell = Shell::new(Config::default(), Vec::new(), Vec::new());
        let mut actions = Vec::new();
        assert!(shell.menu_items(Menu::NotifyWhen, "")[0].selected, "in another app, until chosen otherwise");
        shell.choose(Menu::NotifyWhen, "always", &mut actions);
        shell.choose(Menu::NotifyLonger, "30", &mut actions);
        assert_eq!(shell.config.notifications.when.as_deref(), Some("always"));
        assert_eq!(shell.config.notifications.longer_than, 30);
        assert!(matches!(&actions[..], [Action::SaveConfig, Action::SaveConfig]));
        assert!(shell.menu_items(Menu::NotifyLonger, "").iter().any(|item| item.selected && item.value == "30"));
        // The same again saves nothing; what is not a number is not taken.
        actions.clear();
        shell.choose(Menu::NotifyWhen, "always", &mut actions);
        shell.choose(Menu::NotifyLonger, "30", &mut actions);
        shell.choose(Menu::NotifyLonger, "soon", &mut actions);
        assert!(actions.is_empty());
        // Back at the defaults, the settings are as if never touched.
        shell.choose(Menu::NotifyWhen, "away", &mut actions);
        shell.choose(Menu::NotifyLonger, "0", &mut actions);
        assert_eq!(shell.config.notifications, atroxabot_core::Notifications::default());
    }

    #[test]
    fn the_close_choice_is_listed_kept_and_saved_once() {
        let mut shell = Shell::new(Config::default(), Vec::new(), Vec::new());
        let items = shell.menu_items(Menu::Close, "");
        assert_eq!(items.len(), CloseAction::offered().len());
        assert!(items[0].selected, "the platform's default is the one in use");
        let mut actions = Vec::new();
        shell.choose(Menu::Close, "quit", &mut actions);
        assert_eq!(shell.config.close.as_deref(), Some("quit"));
        assert!(matches!(&actions[..], [Action::SaveConfig]));
        assert!(shell.menu_items(Menu::Close, "").iter().any(|item| item.selected && item.value == "quit"));
        actions.clear();
        shell.choose(Menu::Close, "quit", &mut actions);
        assert!(actions.is_empty(), "the same choice again saves nothing");
    }

    #[test]
    fn every_model_thinks_at_an_effort_of_its_own() {
        let model = |name: &str, efforts: &[&str]| ModelChoice {
            value: name.to_lowercase(),
            label: name.into(),
            efforts: efforts.iter().map(|effort| (*effort).to_owned()).collect(),
            ..ModelChoice::default()
        };
        let all = ["low", "medium", "high", "xhigh", "max"];
        let claude = ConnectionKind::ClaudeAgent;
        let usual = |name: &str| Shell::effort_in_use(claude, &model(name, &all), "");
        assert_eq!((usual("Opus 5.5"), usual("Sonnet 5.5")), ("medium".to_owned(), "high".to_owned()));
        assert_eq!((usual("Haiku 5.5"), usual("Fable 5.2")), ("medium".to_owned(), "medium".to_owned()));
        assert_eq!(Shell::effort_in_use(claude, &model("Opus 5.5", &all), "max"), "max", "a choice stands");
        assert_eq!(
            Shell::effort_in_use(claude, &model("Opus 5.5", &["low", "high"]), "max"),
            "high",
            "unless the model lacks it"
        );
        // A model that takes no effort gets none; Anthropic's API does not list them, and its models take all.
        assert_eq!(Shell::effort_in_use(claude, &model("Haiku", &[]), "high"), "");
        assert_eq!(Shell::effort_in_use(ConnectionKind::OpenAi, &model("gpt", &[]), ""), "");
        assert_eq!(Shell::effort_in_use(ConnectionKind::ClaudeApi, &model("claude-sonnet-5-5", &[]), ""), "high");
    }

    #[test]
    fn providers_are_filed_by_what_they_are() {
        let api =
            |url: &str| Connection { kind: ConnectionKind::OpenAi, base_url: url.into(), ..Connection::default() };
        assert_eq!(icon_key(&Connection::claude_agent()), "claude");
        assert_eq!(icon_key(&api("https://openrouter.ai/api/v1")), "openrouter");
        assert_eq!(icon_key(&api("https://api.OpenAI.com/v1")), "openai");
        assert_eq!(icon_key(&api("http://localhost:11434/v1")), "localhost");
        assert_eq!(icon_key(&api("")), "");
        assert_eq!(Shell::preset_glyph(ConnectionKind::OpenAi, "openrouter"), icon::ROUTE);
    }

    fn claude(value: &str, resolved: &str, description: &str) -> ClaudeModel {
        ClaudeModel {
            value: value.into(),
            resolved: resolved.into(),
            description: description.into(),
            efforts: vec!["low".into(), "high".into()],
            ..ClaudeModel::default()
        }
    }

    /// What Claude Code 2.1.329 lists for an account with every model: its aliases, then full names.
    fn every_model() -> Vec<ClaudeModel> {
        let named = |id: &str, name: &str| claude(id, id, name);
        vec![
            claude("default", "claude-opus-5-5", "Opus 5.5 · Best for everyday, complex tasks"),
            claude("opus", "claude-opus-5-5", "Opus 5.5 · For complex work and everyday tasks"),
            claude("fable", "claude-fable-5-2", "Fable 5.2 · For your toughest challenges"),
            claude("sonnet", "claude-sonnet-5-5", "Sonnet 5.5 · Most efficient for simpler tasks"),
            claude("haiku", "claude-haiku-5-5", "Haiku 5.5 · Fastest for quick answers"),
            named("claude-fable-5-1", "Fable 5.1 · Most capable for your hardest and longest-running tasks"),
            named("claude-haiku-4-5-20251001", "Haiku 4.5 · Fastest for quick answers"),
            named("claude-sonnet-5", "Sonnet 5 · Efficient for routine tasks"),
            named("claude-opus-5", "Opus 5 · Best for everyday, complex tasks"),
            named("claude-fable-5", "Fable 5 · Most capable for your hardest and longest-running tasks"),
            named("claude-opus-4-8", "Opus 4.8 · Best for everyday, complex tasks"),
            named("claude-opus-4-7", "Opus 4.7 · Best for everyday, complex tasks"),
            named("claude-opus-4-6", "Opus 4.6 · Best for everyday, complex tasks"),
            named("claude-sonnet-4-6", "Sonnet 4.6 · Efficient for routine tasks"),
            named("claude-mythos-5-2", ""),
            named("claude-mythos-5-1", ""),
        ]
    }

    /// Claude Code was asked when the app started and listed five models; the session that starts later
    /// is told of all of them, and the menu offers every one: the current ones as Claude Code orders
    /// them, then the earlier versions under a More models row, family by family.
    #[test]
    fn every_model_claude_code_lists_is_offered_and_a_session_brings_the_list_up_to_date() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let own = Connection::claude_agent();
        let mut info = ClaudeInfo { models: every_model()[..5].to_vec(), ..ClaudeInfo::default() };
        info.account.email = "me@example.com".into();
        shell.claude_info(&own.id, Ok(info));
        let names = |shell: &Shell| -> Vec<String> {
            shell.model_choices(&own).into_iter().map(|choice| choice.label).collect()
        };
        assert_eq!(names(&shell), ["Opus 5.5", "Fable 5.2", "Sonnet 5.5", "Haiku 5.5"]);

        let mut actions = Vec::new();
        shell.send("Hello", false, Vec::new(), &mut actions);
        let session = shell.current.clone().expect("a session");
        let offer = AgentEvent::Offer { models: every_model(), version: "2.1.329".into() };
        shell.agent_event(&session, offer, &mut actions);
        let current = ["Opus 5.5", "Fable 5.2", "Sonnet 5.5", "Haiku 5.5", "Mythos 5.2"];
        let earlier = [
            "Opus 5",
            "Opus 4.8",
            "Opus 4.7",
            "Opus 4.6",
            "Fable 5.1",
            "Fable 5",
            "Sonnet 5",
            "Sonnet 4.6",
            "Haiku 4.5",
            "Mythos 5.1",
        ];
        assert_eq!(names(&shell), [&current[..], &earlier[..]].concat());
        assert_eq!(shell.tool(super::super::Cli::Claude), super::super::tools::Tool::Installed("2.1.329".into()));
        // The earlier ones wait under one row, which lists them when it is opened.
        let items = shell.model_items(&own, "", "");
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, ["Opus 5.5", "Fable 5.2", "Sonnet 5.5", "Haiku 5.5", "Mythos 5.2", "More models"]);
        let more: Vec<&str> = items[5].more.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(more, earlier);
        assert!(items[5].more.iter().all(|item| item.detail.is_empty()) && !items[1].detail.is_empty());
        // Searching for one of them finds it.
        let found = shell.model_items(&own, "", "4.8");
        assert!(matches!(&found[..], [_typed, item] if item.value == "claude-opus-4-8"));
        // Typed, every match is listed flat, the earlier versions too.
        let flat: Vec<String> = shell.model_items(&own, "", "fable").into_iter().map(|item| item.label).collect();
        assert_eq!(flat, ["Fable 5.2", "Fable 5.1", "Fable 5"]);
        // An earlier one is chosen by its full name, which is what Claude Code takes.
        shell.choose(Menu::Model, "claude-mythos-5-1", &mut actions);
        assert_eq!(shell.model_in_use(&own, "claude-mythos-5-1").label, "Mythos 5.1");
        // A list that came empty (a process that said nothing of its models) changes nothing.
        shell.agent_event(&session, AgentEvent::Offer { models: Vec::new(), version: String::new() }, &mut actions);
        assert_eq!(names(&shell).len(), 15);
    }

    #[test]
    fn claude_models_come_from_claude_code_with_the_default_first() {
        let agent = Agent::new("Scout");
        let mut shell = Shell::new(Config::default(), vec![agent], Vec::new());
        let own = Connection::claude_agent();
        assert!(shell.model_choices(&own).is_empty(), "nothing until Claude Code has answered");
        assert!(shell.model_items(&own, "", "")[0].inert);
        let info = ClaudeInfo {
            models: vec![
                claude("default", "claude-opus-5-5", "Opus 5.5 · Best for everyday, complex tasks"),
                claude("opus", "claude-opus-5-5", "Opus 5.5 · Best for everyday, complex tasks"),
                claude("claude-fable-5-1[1m]", "claude-fable-5-1", "Fable 5.1 · Most capable"),
                claude("fable", "claude-fable-5-2", "Fable 5.2 · Most capable"),
            ],
            ..ClaudeInfo::default()
        };
        shell.claude_info(&own.id, Ok(info));
        let choices = shell.model_choices(&own);
        let names: Vec<(&str, bool)> = choices.iter().map(|c| (c.label.as_str(), c.earlier)).collect();
        let listed = [("Opus 5.5", false), ("Fable 5.2", false), ("Fable 5.1", true)];
        assert_eq!(names, listed, "aliases once, and an earlier version after the current ones");
        assert_eq!(shell.model_in_use(&own, "").label, "Opus 5.5", "no choice means the default, by its name");
        let items = shell.model_items(&own, "", "");
        assert!(items[0].selected && !items[1].selected, "the default is the one in use");

        let mut actions = Vec::new();
        shell.choose(Menu::Model, "fable", &mut actions);
        assert_eq!(shell.selected_agent().unwrap().model, "fable");
        shell.choose(Menu::Model, "default", &mut actions);
        assert_eq!(shell.selected_agent().unwrap().model, "", "the default is not pinned");

        // An effort chosen for one model follows to the next.
        let mut agent = shell.selected_agent().unwrap().clone();
        agent.effort = "high".into();
        shell.update_agent(agent, &mut actions);
        shell.choose(Menu::Model, "fable", &mut actions);
        assert_eq!(shell.selected_agent().unwrap().effort, "high");
        shell.choose(Menu::Model, "default", &mut actions);
        assert_eq!(shell.selected_agent().unwrap().effort, "high");
    }

    /// A session keeps the name its model was picked by; Claude Code lists the same model by its alias in
    /// one answer and by its full name in another (both seen from 2.1.351). Either way it is that model.
    #[test]
    fn a_model_keeps_its_name_whichever_way_claude_code_lists_it() {
        let own = Connection::claude_agent();
        let listing = |fable: &str| ClaudeInfo {
            models: vec![
                claude("default", "claude-opus-5-5", "Opus 5.5 · For complex work"),
                claude("opus", "claude-opus-5-5", "Opus 5.5 · For complex work"),
                claude(fable, "claude-fable-5-2", "Fable 5.2 · For your toughest challenges"),
                claude("claude-fable-5-1", "claude-fable-5-1", "Fable 5.1 · For your toughest challenges"),
            ],
            ..ClaudeInfo::default()
        };
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        for listed in ["fable", "claude-fable-5-2"] {
            shell.claude_info(&own.id, Ok(listing(listed)));
            for kept in ["fable", "claude-fable-5-2"] {
                let model = shell.model_in_use(&own, kept);
                assert_eq!((model.label.as_str(), model.value.as_str()), ("Fable 5.2", listed), "{kept} of {listed}");
                assert_eq!(Shell::effort_in_use(own.kind, &model, "high"), "high");
            }
            assert_eq!(shell.model_in_use(&own, "claude-fable-5-1").label, "Fable 5.1", "an earlier one stays itself");
            assert_eq!(shell.model_in_use(&own, "opus").value, "default", "two names of one model");
        }
        // One the account does not list at all is still called by a name people use.
        assert_eq!(shell.model_in_use(&own, "claude-mythos-5-2").label, "Mythos 5.2");
        assert_eq!(shell.model_in_use(&own, "sonnet").label, "Sonnet");
    }

    /// The app opens on what each account offered the last time, until it answers anew.
    #[test]
    fn a_model_has_its_name_and_effort_from_the_first_frame() {
        let own = Connection::claude_agent();
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let info = ClaudeInfo { models: every_model(), ..ClaudeInfo::default() };
        shell.claude_info(&own.id, Ok(info));
        let mut actions = Vec::new();
        shell.keep_models(&own.id, &mut actions);
        let Some(Action::SaveModels(kept)) = actions.pop() else { panic!("what it offers is kept") };
        shell.keep_models(&own.id, &mut actions);
        assert!(actions.is_empty(), "the same again saves nothing");

        let written = serde_json::to_vec(&kept).unwrap();
        let mut next = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        assert_eq!(next.model_in_use(&own, "").label, "Loading models…", "nothing was kept yet");
        next.set_models(serde_json::from_slice(&written).unwrap());
        let mut agent = Agent::new("Scout");
        (agent.model, agent.effort) = ("fable".into(), "high".into());
        assert_eq!(next.thinks_with(&own, &agent), "Fable 5.2 · High");
        assert_eq!(next.model_in_use(&own, "").label, "Opus 5.5");
        assert!(next.model_choices(&own).is_empty(), "only for showing: what is offered is for the account to say");
        // An account that cannot answer keeps what it offered.
        next.claude_info(&own.id, Err(atroxabot_core::ClaudeError::NotFound));
        next.keep_models(&own.id, &mut actions);
        assert!(actions.is_empty() && next.thinks_with(&own, &agent) == "Fable 5.2 · High");
    }

    #[test]
    fn api_models_are_listed_narrowed_and_typed() {
        let mut agent = Agent::new("Scout");
        agent.connection = "or".into();
        let mut config = Config::default();
        let connection = Connection {
            id: "or".into(),
            kind: ConnectionKind::OpenAi,
            name: "OpenRouter".into(),
            ..Connection::default()
        };
        config.connections.push(connection.clone());
        let mut shell = Shell::new(config, vec![agent], Vec::new());
        let listed = vec![
            Model { id: "x/alpha".into(), name: "Alpha".into(), ..Model::default() },
            Model { id: "y/beta".into(), ..Model::default() },
        ];
        shell.models_loaded("or", Ok(listed));
        let all = shell.model_items(&connection, "", "");
        assert_eq!(all.iter().map(|i| i.value.as_str()).collect::<Vec<_>>(), ["x/alpha", "y/beta"]);
        assert!(all[0].selected, "the first is the default");
        let narrowed = shell.model_items(&connection, "", "ALP");
        assert_eq!(narrowed.iter().map(|i| i.value.as_str()).collect::<Vec<_>>(), ["ALP", "x/alpha"]);
    }

    #[test]
    fn folders_and_efforts_read_well() {
        assert_eq!(folder_name("C:\\code\\parser\\"), "parser");
        assert_eq!(folder_name("/home/me/work"), "work");
        assert_eq!(folder_name("/"), "/");
        assert_eq!((effort_label("medium"), effort_label("xhigh"), effort_label("odd")), ("Medium", "Extra", "odd"));
        assert_eq!(model_name("claude-opus-5-5").as_deref(), Some("Opus 5.5"));
        assert_eq!(model_name("claude-haiku-4-5-20251001").as_deref(), Some("Haiku 4.5"));
        assert_eq!(model_name("claude-fable-5").as_deref(), Some("Fable 5"));
        assert_eq!((model_name("gpt-5"), model_name(""), model_name("claude-")), (None, None, None));
    }
}
