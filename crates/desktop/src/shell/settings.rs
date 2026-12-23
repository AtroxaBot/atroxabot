//! The settings, a modal laid out as the app is: its pages down the window's own ground at the left, and the one
//! open on a canvas beside them. What belongs together is on one page: the app itself (`General`, `Appearance`,
//! `Notifications`), what agents work with (`Providers` with the tool, the version and the accounts of each in
//! one place, `Sessions`, `Skills`, `Integrations`), and speaking (`Dictation`, `Calls`).
//!
//! A page is rows on sheets (`group.rs`). Adding something is always the same: the last row of its list, a
//! choice of what to add where there is one, then only the fields that choice needs, in the list's place.

#![expect(clippy::many_single_char_names, reason = "p, t, x, y and w are the drawing code's names everywhere")]

use arboard::Clipboard;
use atroxabot_core::{ClaudeMcpServer, Connection, ConnectionKind, McpServer, VoiceSettings};
use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::CursorIcon;

use super::group::{Group, PAD, UNDER, at_right, button_width, caption, icon_at, note};
use super::menu::Menu;
use super::place::{Line, Place, Typing};
use super::providers::CUSTOM;
use super::skills::SkillsPage;
use super::voice::SpeechPage;
use super::widgets::{Scroll, chip, come_up, line_field, modal, toggle};
use super::{Connectors, Shell};
use crate::app::Action;
use crate::editor::Editor;
use crate::form::Fields;
use crate::notice::{self, Kind, When};
use crate::paint::{Painter, Rect, fade, mix};
use crate::theme::{self, Palette, Scheme};
use crate::tray::CloseAction;
use crate::ui::{ButtonStyle, Ui, button, icon, icon_button, id};

/// The modal's size.
const SIZE: (f32, f32) = (980.0, 720.0);
/// Width of the list of pages at its left.
const NAV: f32 = 200.0;
/// Height of the strip over a page that says which it is: the page scrolls away under it.
const HEAD: f32 = 64.0;
/// How far a page stays from the sides of its canvas.
const SIDE: f32 = 32.0;
/// How tall an entry of the list of pages is.
const ENTRY: f32 = 34.0;
/// The modal's text fields, by index.
pub(super) const NAME: usize = 0;
pub(super) const URL: usize = 1;
pub(super) const KEY: usize = 2;
const VARS: usize = 3;

/// A page of the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Tab {
    /// The app itself: its version, its window, what it shows and where its data is.
    General,
    /// How it looks.
    Appearance,
    /// What the system tells the user while they look elsewhere.
    Notifications,
    /// The accounts, each with the tool that runs it, and the API providers.
    Providers,
    /// How sessions work, and the git worktrees they work in.
    Sessions,
    /// The skills every agent has.
    Skills,
    /// MCP servers, and each Claude account's own.
    Integrations,
    /// Speaking instead of typing.
    Dictation,
    /// The voice providers of calls.
    Calls,
}

impl Tab {
    /// The pages, in their order: the app, its agents, speaking. They stand in one even list.
    const ALL: [Self; 9] = [
        Self::General,
        Self::Appearance,
        Self::Notifications,
        Self::Providers,
        Self::Sessions,
        Self::Skills,
        Self::Integrations,
        Self::Dictation,
        Self::Calls,
    ];

    fn label(self) -> (&'static str, char) {
        match self {
            Self::General => ("General", icon::SETTINGS),
            Self::Appearance => ("Appearance", icon::PALETTE),
            Self::Notifications => ("Notifications", icon::BELL),
            Self::Providers => ("Providers", icon::PLUG),
            Self::Sessions => ("Sessions", icon::MESSAGE),
            Self::Skills => ("Skills", icon::SPARKLES),
            Self::Integrations => ("Integrations", icon::LINK),
            Self::Dictation => ("Dictation", icon::MIC),
            Self::Calls => ("Calls", icon::PHONE),
        }
    }
}

/// The voice providers: what the config calls them, their name, and a line about them.
const VOICE_PROVIDERS: [(&str, &str, &str); 2] =
    [("fish", "Fish Audio", "Expressive voices and clones"), ("elevenlabs", "ElevenLabs", "Fast, natural voices")];

/// Saves `key` as the key of the voice provider at `index` of [`VOICE_PROVIDERS`]. The first one added is
/// the one calls use; one added beside it leaves that to "Use for calls".
fn add_voice(voice: &mut VoiceSettings, index: usize, key: String) {
    let first = voice.fish_key.is_none() && voice.elevenlabs_key.is_none();
    match index {
        0 => voice.fish_key = Some(key),
        _ => voice.elevenlabs_key = Some(key),
    }
    if first {
        VOICE_PROVIDERS[index.min(VOICE_PROVIDERS.len() - 1)].0.clone_into(&mut voice.provider);
    }
}

/// Forgets the key of the voice provider at `index` of [`VOICE_PROVIDERS`]. Calls go on with the other one
/// where that has a key: the page says so, and a call must not ask for the key that was just deleted.
fn remove_voice(voice: &mut VoiceSettings, index: usize) {
    let (gone, left, other) = match index {
        0 => (&mut voice.fish_key, &voice.elevenlabs_key, 1),
        _ => (&mut voice.elevenlabs_key, &voice.fish_key, 0),
    };
    *gone = None;
    if left.is_some() {
        VOICE_PROVIDERS[other].0.clone_into(&mut voice.provider);
    }
}

/// What is being added, if anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Adding {
    Nothing,
    /// An account of this kind (Claude, Codex, Antigravity or Grok Build): which one is being chosen, the one
    /// in the user's terminal or one kept apart.
    PickAccount(ConnectionKind),
    /// An account of this kind, kept apart: it only needs a name.
    Account(ConnectionKind),
    /// An API provider: which one is being chosen.
    PickProvider,
    /// The API provider with this preset: its key (and, for a custom one, its name and address).
    Provider(usize),
    /// A voice provider: which one is being chosen.
    PickVoice,
    /// The voice provider with this index: its key.
    Voice(usize),
    /// A name or word of the user's own, for what hears them.
    Word,
    /// An MCP server, local (`false`) or remote (`true`).
    Mcp(bool),
}

/// The open settings.
pub(super) struct Settings {
    tab: Tab,
    pub(super) fields: Fields,
    pub(super) adding: Adding,
    /// What a custom API provider speaks.
    pub(super) custom_kind: ConnectionKind,
    /// The provider being renamed (by id), and its name as typed so far.
    renaming: Option<(String, Editor)>,
    /// Enter was pressed while renaming: the name is kept on the next frame.
    renamed: bool,
    pub(super) scroll: Scroll,
    /// The Dictation page's own state.
    pub(super) speech: SpeechPage,
    /// The skills page's own state.
    skills: SkillsPage,
    /// The folder left of a worktree whose remove button was clicked once.
    armed: Option<String>,
    /// The page with the worktrees was shown: what is on disk was asked for.
    listed: bool,
    /// Enter was pressed in a field of the form being filled in: it ends on the next frame, when it can.
    entered: bool,
    /// Where the form being filled in was drawn this frame, and whether it is still being brought into sight.
    form: Option<(f32, f32)>,
    reveals: bool,
    /// The page is shown scrolled to its end: for a snapshot of what is at its foot.
    #[cfg(test)]
    pub(super) at_end: bool,
}

impl Settings {
    /// The settings, opened at `tab`. Saved keys are never shown: a key's
    /// field only exists while one is being added.
    pub fn new(tab: Tab) -> Self {
        let empty = Editor::default;
        Self {
            tab,
            fields: Fields::new([empty(), empty(), empty(), empty()], [false, false, false, true]).secret(KEY),
            adding: Adding::Nothing,
            custom_kind: ConnectionKind::OpenAi,
            renaming: None,
            renamed: false,
            scroll: Scroll::default(),
            speech: SpeechPage::default(),
            skills: SkillsPage::new(),
            armed: None,
            listed: false,
            entered: false,
            form: None,
            reveals: false,
            #[cfg(test)]
            at_end: false,
        }
    }

    /// Whether the page shown lists the worktrees on disk.
    pub(super) fn shows_worktrees(&self) -> bool {
        self.tab == Tab::Sessions
    }

    /// Starts (or with [`Adding::Nothing`] ends) adding something: its
    /// fields start empty, the first of them with the keyboard.
    pub(super) fn add(&mut self, adding: Adding) {
        self.adding = adding;
        (self.reveals, self.entered) = (adding != Adding::Nothing, false);
        for index in [NAME, URL, KEY, VARS] {
            self.fields.replace(index, "");
        }
        if let Some(first) = self.visible().first() {
            self.fields.focus(*first);
        }
    }

    /// Fills in the form on screen: `text` in its field `index`, and Enter.
    #[cfg(test)]
    pub(super) fn enter(&mut self, index: usize, text: &str) {
        self.fields.replace(index, text);
        self.entered = true;
    }

    /// The page on screen.
    #[cfg(test)]
    pub(super) fn tab(&self) -> Tab {
        self.tab
    }

    /// Opens a repository on the skills page, as a click on it would.
    #[cfg(test)]
    pub(super) fn open_skills(&mut self, source: atroxabot_core::skills::Source) {
        self.skills.show(source);
    }

    /// The fields on screen now, in order: Tab moves among these.
    fn visible(&self) -> Vec<usize> {
        match (self.tab, self.adding) {
            (Tab::Providers, Adding::Account(_)) => vec![NAME],
            (Tab::Providers, Adding::Provider(CUSTOM)) => vec![NAME, URL, KEY],
            (Tab::Providers, Adding::Provider(_)) | (Tab::Calls, Adding::Voice(_)) => vec![KEY],
            (Tab::Dictation, Adding::Word) => vec![NAME, URL],
            (Tab::Integrations, Adding::Mcp(_)) => vec![NAME, URL, VARS],
            _ => Vec::new(),
        }
    }

    /// A key: Esc steps back out of what is being added, then leaves
    /// (returns `true`); Tab moves between the fields shown; the rest edits.
    pub fn key(&mut self, event: &KeyEvent, mods: ModifiersState, clipboard: &mut Option<Clipboard>) -> bool {
        // A provider's name being changed takes the keys: Enter keeps it, Esc drops it.
        if let Some((_, editor)) = &mut self.renaming {
            match &event.logical_key {
                Key::Named(NamedKey::Escape) => self.renaming = None,
                Key::Named(NamedKey::Enter) => self.renamed = true,
                _ => {
                    crate::ui::edit_key(editor, event, mods, clipboard);
                }
            }
            return false;
        }
        if self.tab == Tab::Skills {
            let depth = self.skills.depth();
            let left = self.skills.key(event, mods, clipboard);
            if self.skills.depth() != depth {
                self.scroll.reset();
            }
            return left;
        }
        // The keys that dictate are chosen by pressing them: none of those is anything else meanwhile.
        if self.tab == Tab::Dictation && self.choosing_key(event, mods) {
            return false;
        }
        let visible = self.visible();
        match &event.logical_key {
            Key::Named(NamedKey::Escape) if self.adding != Adding::Nothing => self.add(Adding::Nothing),
            // From the models back to the page they are chosen for.
            Key::Named(NamedKey::Escape) if self.tab == Tab::Dictation && self.back_from_models() => {}
            Key::Named(NamedKey::Escape) => return true,
            Key::Named(NamedKey::Tab) => {
                let at = visible.iter().position(|index| *index == self.fields.focused()).unwrap_or(0);
                let step = if mods.shift_key() { visible.len().saturating_sub(1) } else { 1 };
                if let Some(next) = visible.get((at + step) % visible.len().max(1)) {
                    self.fields.focus(*next);
                }
            }
            // Enter is the form's button, but where it starts a line.
            Key::Named(NamedKey::Enter)
                if visible.contains(&self.fields.focused()) && self.fields.focused() != VARS =>
            {
                self.entered = true;
            }
            // Only a field on screen takes what is typed.
            _ if visible.contains(&self.fields.focused()) => {
                self.fields.key(event, mods, clipboard);
            }
            _ => {}
        }
        false
    }

    /// Text committed by an input method.
    pub fn commit(&mut self, text: &str) {
        if let Some((_, editor)) = &mut self.renaming {
            editor.insert(text);
        } else if self.tab == Tab::Skills {
            self.skills.commit(text);
        } else if self.visible().contains(&self.fields.focused()) {
            self.fields.insert(text);
        }
    }

    /// Where what the user types goes.
    pub(super) fn typing(&self) -> Typing {
        let place = |line: Line| Typing::Place(Place::Settings(line));
        if self.renaming.is_some() {
            return place(Line::Rename);
        }
        if self.tab == Tab::Skills {
            return self.skills.line().map_or(Typing::Nowhere, place);
        }
        match self.fields.focused() {
            index if !self.visible().contains(&index) => Typing::Nowhere,
            // An API key, and variables that mostly hold one.
            KEY | VARS => Typing::Hidden,
            index => place(Line::Field(index)),
        }
    }

    /// The text box `line`, while it is on screen.
    pub(super) fn editor(&mut self, line: Line) -> Option<&mut Editor> {
        match line {
            Line::Rename => self.renaming.as_mut().map(|(_, editor)| editor),
            Line::Address | Line::Filter if self.tab != Tab::Skills || self.skills.line() != Some(line) => None,
            Line::Address | Line::Filter => Some(self.skills.editor(line == Line::Filter)),
            Line::Field(index) => self.visible().contains(&index).then(|| self.fields.editor(index)),
        }
    }

    /// Where the caret is, for the input method's window.
    pub fn caret(&self) -> Option<Rect> {
        if self.tab == Tab::Skills {
            return self.skills.caret();
        }
        self.fields.caret()
    }

    /// Has the provider `id`, called `name` so far, be given another name: what is typed goes to its row.
    pub(super) fn rename(&mut self, id: &str, name: &str) {
        let mut editor = Editor::default();
        editor.insert(name);
        editor.select_all();
        (self.renaming, self.renamed) = (Some((id.to_owned(), editor)), false);
    }

    /// The box in which the provider `id`, called `name`, is given another name, `inset` into its row `rect`
    /// and leaving `room` at its right. Returns the new name once one was entered (Enter, or a click elsewhere).
    pub(super) fn name_field(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        rect: Rect,
        (id, name): (&str, &str),
        (inset, room): (f32, f32),
    ) -> Option<String> {
        let t = p.theme;
        let (_, editor) = self.renaming.as_mut().filter(|(renamed, _)| renamed == id)?;
        let tall = 34.0;
        let width = (rect.w - inset - room).min(300.0);
        let field = Rect::new(rect.x + inset - 10.0, rect.y + (rect.h - tall) * 0.5, width, tall);
        p.bordered(field, t.bg, theme::RADIUS_SM, 1.0, t.border_focus);
        let inner = Rect::new(field.x + 10.0, field.y, field.w - 20.0, field.h);
        line_field(p, ui, inner, editor, ("Name", theme::ROW), true);
        if !self.renamed && (!ui.pressed || ui.hovered(field)) {
            return None;
        }
        let typed = editor.text().split_whitespace().collect::<Vec<_>>().join(" ");
        (self.renaming, self.renamed) = (None, false);
        Some(typed).filter(|typed| !typed.is_empty() && typed != name)
    }

    /// Whether the provider `id` is being renamed: its row then leaves its name to the field.
    pub(super) fn is_renaming(&self, id: &str) -> bool {
        self.renaming.as_ref().is_some_and(|(renamed, _)| renamed == id)
    }

    /// A text field `index` in `rect`.
    pub(super) fn field(&mut self, p: &mut Painter, ui: &mut Ui, index: usize, rect: Rect, hint: &str) {
        let layout = self.fields.layout(p, index, rect.w);
        self.fields.draw(index, p, ui, rect, layout, hint, true);
    }

    /// Where the entry of `tab` stands in the list of pages, from the first one's top.
    fn place(tab: Tab) -> f32 {
        let nth = Tab::ALL.iter().position(|page| *page == tab).unwrap_or_default();
        nth as f32 * (ENTRY + 2.0)
    }

    /// The pages, down the left of `card`. Returns the one that was clicked.
    fn pages(&self, p: &mut Painter, ui: &mut Ui, card: Rect) -> Option<Tab> {
        let t = p.theme;
        p.label("Settings", theme::HEADING, card.x + 22.0, card.y + 22.0, t.text);
        let (x, top, w) = (card.x + 10.0, card.y + 62.0, NAV - 20.0);
        // What marks the open page glides from the one to the other.
        let at = ui.glide(id("settings-open"), Self::place(self.tab));
        p.rect(Rect::new(x, top + at, w, ENTRY), t.active, theme::RADIUS_SM);
        let mut clicked = None;
        for tab in Tab::ALL {
            let (label, glyph) = tab.label();
            let item = Rect::new(x, top + Self::place(tab), w, ENTRY);
            let (hovered, open) = (ui.hovered(item), self.tab == tab);
            let lit = ui.anim(id(("settings-tab", label)), f32::from(u8::from(hovered || open)));
            if !open {
                p.rect(item, fade(t.hover, lit), theme::RADIUS_SM);
            }
            let ink = mix(t.text_muted, t.text, lit);
            icon::draw(p, glyph, (item.x + 18.0, item.y + ENTRY * 0.5), 15.0, ink);
            let words = p.layout(label, theme::SMALL, None);
            p.text(&words, item.x + 36.0, item.y + (ENTRY - words.height()) * 0.5, ink);
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(item) && !open {
                    clicked = Some(tab);
                }
            }
        }
        clicked
    }

    /// Opens the page `tab`, as it is when nothing was done on it.
    fn turn_to(&mut self, tab: Tab) {
        self.tab = tab;
        self.add(Adding::Nothing);
        (self.renaming, self.renamed) = (None, false);
        self.skills = SkillsPage::new();
        self.speech = SpeechPage::default();
        (self.armed, self.listed, self.reveals) = (None, false, false);
        self.scroll.reset();
    }

    /// Draws the settings over `view`. Returns whether they were left.
    pub fn draw(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        view: Rect,
        shell: &mut Shell,
        scheme: Scheme,
        actions: &mut Vec<Action>,
    ) -> bool {
        let t = p.theme;
        let (card, outside) = modal(p, ui, view, SIZE, "settings");
        let mut leave = outside && shell.menu.is_none();
        // As the app itself: the list on the window's ground, the page on a canvas that lies on it.
        p.rect(card.inset(1.0), t.panel, theme::RADIUS_LG - 1.0);
        if let Some(tab) = self.pages(p, ui, card) {
            self.turn_to(tab);
        }
        let canvas = Rect::new(card.x + NAV, card.y + theme::GAP, card.w - NAV - theme::GAP, card.h - 2.0 * theme::GAP);
        p.rect(canvas, t.bg, theme::CANVAS_RADIUS);

        // Which page it is, over what scrolls; one that opened from another leads back to it.
        let within = match self.tab {
            Tab::Skills => self.skills.repository_name(&shell.skills),
            Tab::Dictation if self.speech.choosing => Some("Speech model".to_owned()),
            _ => None,
        };
        let (x, w) = (canvas.x + SIDE, canvas.w - 2.0 * SIDE);
        let back = within.is_some();
        let key = id(("settings-page", self.tab, back));
        let mut title = p.layout(within.as_deref().unwrap_or(self.tab.label().0), theme::TITLE, None);
        title.truncate(p.fonts, w - 90.0);
        let mid = canvas.y + 6.0 + HEAD * 0.5;
        if back && icon_button(p, ui, Rect::new(x - 9.0, mid - 15.0, 30.0, 30.0), icon::CHEVRON_LEFT, true) {
            match self.tab {
                Tab::Skills => self.skills.back(),
                _ => {
                    self.back_from_models();
                }
            }
            self.scroll.reset();
        }
        p.text(&title, x + if back { 28.0 } else { 0.0 }, mid - title.height() * 0.5, t.text);
        if icon_button(p, ui, Rect::new(canvas.right() - 44.0, mid - 15.0, 30.0, 30.0), icon::X, true) {
            leave = true;
        }

        let area = Rect::new(canvas.x, canvas.y + HEAD, canvas.w, canvas.h - HEAD);
        let offset = self.scroll.update(ui, ui.hovered(area));
        // A line under the title says that the page goes on above.
        p.rect(Rect::new(area.x, area.y - 1.0, area.w, 1.0), fade(t.border, (offset / 16.0).min(1.0)), 0.0);
        let clip = p.push_clip(area);
        let before = ui.within.replace(area);
        let (since, top) = (p.here(), area.y + 10.0 - offset);
        let at = (x, top, w);
        let end = match self.tab {
            Tab::General => Self::general(p, ui, at, shell, actions),
            Tab::Appearance => Self::appearance(p, ui, at, shell, scheme, actions),
            Tab::Notifications => Self::notifications(p, ui, at, shell, actions),
            Tab::Providers => self.providers(p, ui, at, shell, actions),
            Tab::Sessions => {
                let (end, left) = self.sessions(p, ui, at, shell, actions);
                leave |= left;
                end
            }
            Tab::Skills => {
                let depth = self.skills.depth();
                let end = self.skills.draw(p, ui, at, shell, actions);
                if self.skills.depth() != depth {
                    self.scroll.reset();
                }
                end
            }
            Tab::Integrations => self.integrations(p, ui, at, shell, actions),
            Tab::Dictation => self.dictation(p, ui, at, shell, actions),
            Tab::Calls => self.calls(p, ui, at, shell, actions),
        };
        come_up(p, ui, since, key);
        ui.within = before;
        p.set_clip(clip);
        let content = end + offset - area.y + UNDER;
        // What was just opened to fill in is brought into sight, until the user turns the wheel.
        if let Some((from, to)) = self.form.take().filter(|_| self.reveals) {
            self.scroll.reveal(from + offset - area.y - 12.0, to + offset - area.y + 16.0, area.h);
            self.reveals = ui.animating && ui.scroll == 0.0;
        }
        self.scroll.finish(ui, content, area.h);
        #[cfg(test)]
        if self.at_end {
            self.scroll.jump_to_end();
        }
        self.scroll.bar(p, ui, area, content);
        leave
    }

    /// Room for a form on the sheet `group`, `tall` high and its fields `inset` from the left: it is brought into
    /// sight as it opens.
    pub(super) fn form(&mut self, p: &mut Painter, group: &mut Group, tall: f32, inset: f32) -> Rect {
        let rect = group.space(p, tall, inset);
        self.form = Some((rect.y, rect.bottom()));
        rect
    }

    /// The two buttons a form ends with, at the foot of `form`: what leaves it, and `yes`, which can be
    /// pressed when all it needs is there. Returns which was clicked.
    pub(super) fn form_ends(p: &mut Painter, ui: &mut Ui, form: Rect, yes: &str, ready: bool) -> Option<Ends> {
        let row = Rect::new(form.x, form.bottom() - PAD - 34.0, form.w, 34.0);
        let width = button_width(p, yes);
        let done = button(p, ui, at_right(row, width, 0.0), yes, ButtonStyle::Primary, ready);
        let cancel = at_right(row, button_width(p, "Cancel"), width + 8.0);
        if button(p, ui, cancel, "Cancel", ButtonStyle::Ghost, true) {
            return Some(Ends::Left);
        }
        done.then_some(Ends::Done)
    }

    /// [`Settings::form_ends`] for a form of the settings' own fields, where Enter is its `yes` too.
    pub(super) fn ends(&mut self, p: &mut Painter, ui: &mut Ui, form: Rect, yes: &str, ready: bool) -> Option<Ends> {
        let entered = std::mem::take(&mut self.entered);
        Self::form_ends(p, ui, form, yes, ready).or((entered && ready).then_some(Ends::Done))
    }

    /// The app itself: its version, its window, what it shows of the user, and its files.
    fn general(
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> f32 {
        let y = super::update::draw(p, ui, (x, y, w), shell, actions) + UNDER;

        let mut group = Group::open(p, "general", (x, y, w));
        let closing = CloseAction::from_key(shell.config.close.as_deref());
        group.choice(p, ui, shell, ("When you close the window", closing.detail()), (closing.label(), Menu::Close));
        // A long turn is not cut short by the computer going to sleep under it.
        let awake = ("Keep the computer awake", "While an agent works. The screen may still turn off.");
        if group.switch(p, ui, awake, shell.config.keep_awake) {
            shell.config.keep_awake = !shell.config.keep_awake;
            actions.push(Action::SaveConfig);
        }
        // Not where the system cannot do it, nor on a computer with nothing to divide.
        if shell.cores > 1 {
            let free =
                ("Keep cores free", "What agents run, such as builds and renders, leaves them to other programs.");
            let label = shell.cores_label(shell.cores_free());
            group.choice(p, ui, shell, free, (&label, Menu::CoresFree));
        }
        // For streaming or sharing the screen: what is private shows nowhere.
        let streamer = ("Streamer mode", "Hides names, email addresses, keys and paths while others see your screen.");
        if group.switch(p, ui, streamer, shell.config.streamer) {
            shell.toggle_streamer(actions);
        }
        let y = group.close(p, ui) + UNDER;

        let mut group = Group::open(p, "data", (x, y, w));
        let data = ("Your data", "Agents, sessions, notes and settings are files in one folder.");
        if group.button(p, ui, data, ("Open folder", ButtonStyle::Soft)) {
            actions.push(Action::OpenDataDir);
        }
        group.close(p, ui)
    }

    /// How the app looks: the themes, each as a small picture of the app in it, and whose colour it wears.
    fn appearance(
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        shell: &mut Shell,
        scheme: Scheme,
        actions: &mut Vec<Action>,
    ) -> f32 {
        const BETWEEN: f32 = 16.0;
        let t = p.theme;
        let (mut y, _) = caption(p, ui, (x, y, w), "Theme", None);
        let agent = shell.selected_agent().filter(|_| !shell.config.plain_accent).map(Shell::color_of);
        let count = Scheme::ALL.len() as f32;
        let wide = ((w - BETWEEN * (count - 1.0)) / count).floor();
        let tall = (wide * 0.66).round();
        for (index, option) in Scheme::ALL.into_iter().enumerate() {
            let rect = Rect::new(x + index as f32 * (wide + BETWEEN), y, wide, tall);
            let whole = Rect::new(rect.x, rect.y, wide, tall + 34.0);
            let (hovered, chosen) = (ui.hovered(whole), option == scheme);
            let ring = ui.spring(id(("theme", option.key())), f32::from(u8::from(chosen)));
            let lit = ui.anim(id(("theme-lit", option.key())), f32::from(u8::from(hovered || chosen)));
            // The one in use stands in a ring of the text's own ink, a little off its picture.
            if ring > 0.0 {
                p.bordered(rect.inset(-4.0), t.bg, theme::RADIUS + 4.0, 2.0, fade(t.text, ring));
            }
            let own = option.palette();
            preview(p, rect, &agent.map_or(*own, |color| own.in_color(color)), mix(t.border, t.border_strong, lit));
            let name = p.layout(option.label(), theme::ROW, None);
            let ink = mix(t.text_muted, t.text, lit);
            p.text(&name, rect.x + (wide - name.width()) * 0.5, rect.bottom() + 12.0, ink);
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(whole) && !chosen {
                    actions.push(Action::SetTheme(option));
                }
            }
        }
        y += tall + 34.0 + UNDER;

        let mut group = Group::open(p, "looks", (x, y, w));
        let colour =
            ("Each agent's own colour", "In a conversation, buttons and what needs you take the colour of its agent.");
        if group.switch(p, ui, colour, !shell.config.plain_accent) {
            shell.config.plain_accent = !shell.config.plain_accent;
            actions.push(Action::SaveConfig);
        }
        group.close(p, ui)
    }

    /// What the system tells the user while they look elsewhere: whether, when and how it
    /// shows a notification, which news is worth one, and whether the window's button flashes.
    fn notifications(
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> f32 {
        let before = shell.config.notifications.clone();
        let mut settings = before.clone();

        let mut group = Group::open(p, "notices", (x, y, w));
        let shown = ("Show notifications", "When an agent needs you or is done, while you look elsewhere.");
        if group.switch(p, ui, shown, !settings.off) {
            settings.off = !settings.off;
        }
        // How they are shown matters only while they are.
        if !settings.off {
            let when = When::from_key(settings.when.as_deref());
            group.choice(p, ui, shell, ("When", when.detail()), (when.label(), Menu::NotifyWhen));
            if group.switch(p, ui, ("Play a sound", ""), !settings.silent) {
                settings.silent = !settings.silent;
            }
            let said = ("Show what was said", "A line of the conversation. Off, only which agent and what happened.");
            if group.switch(p, ui, said, !settings.hide_text) {
                settings.hide_text = !settings.hide_text;
            }
        }
        let flash = if cfg!(target_os = "macos") { "Bounce the Dock icon" } else { "Flash the taskbar button" };
        if group.switch(p, ui, (flash, ""), !settings.no_flash) {
            settings.no_flash = !settings.no_flash;
        }
        let y = group.close(p, ui) + UNDER;

        // Which news is worth telling: what is off here neither shows nor flashes.
        let (y, _) = caption(p, ui, (x, y, w), "Tell me when", None);
        let mut group = Group::open(p, "news", (x, y, w));
        for kind in Kind::ALL {
            let said = settings.says(kind.key());
            if group.switch(p, ui, (kind.label(), ""), said) {
                settings.say(kind.key(), !said);
            }
            // A quick answer is read as it comes: only a turn the user walked away from needs a word.
            if kind == Kind::Finished && said {
                let short = ("Not for short turns", "A reply that comes sooner than this is not told.");
                let label = notice::length_label(settings.longer_than);
                group.choice(p, ui, shell, short, (&label, Menu::NotifyLonger));
            }
        }
        if settings != before {
            shell.config.notifications = settings;
            actions.push(Action::SaveConfig);
        }
        group.close(p, ui)
    }

    /// How sessions work, and the git worktrees they work in. Returns where the page ends, and whether a
    /// session was opened from it.
    fn sessions(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> (f32, bool) {
        let mut group = Group::open(p, "sessions", (x, y, w));
        // The guess at the next message, in the message box: Claude Code's own, and Codex's when asked.
        let guess = ("Suggest what to say next", "On Claude and Codex accounts; Tab takes it. Uses a little usage.");
        if group.switch(p, ui, guess, shell.suggesting()) {
            shell.set_suggesting(!shell.suggesting());
            actions.push(Action::SaveConfig);
        }
        // An agent's lead: how much it puts to work at once.
        let lead = ("Sessions a lead runs at once", "The others wait their turn.");
        let most = shell.at_once().to_string();
        group.choice(p, ui, shell, lead, (&most, Menu::LeadAtOnce));
        let y = group.close(p, ui) + UNDER;

        // Looked at afresh when the page opens; their sizes follow.
        if !std::mem::replace(&mut self.listed, true) {
            shell.sweep_worktrees(actions);
        }
        let (end, open) = super::worktrees::section(p, ui, (x, y, w), shell, &mut self.armed, actions);
        // A worktree leads to its session.
        let agent = open.as_ref().and_then(|session| {
            shell.sessions.iter().find(|known| known.id == *session).map(|known| known.agent.clone())
        });
        let (Some(session), Some(agent)) = (open, agent) else { return (end, false) };
        shell.open_found(&agent, &session, actions);
        (end, true)
    }

    /// The voice providers of calls, and what listens on one.
    fn calls(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> f32 {
        let mut changed = false;
        let has_key = |shell: &Shell, index: usize| match index {
            0 => shell.config.voice.fish_key.is_some(),
            _ => shell.config.voice.elevenlabs_key.is_some(),
        };
        let missing: Vec<usize> = (0..VOICE_PROVIDERS.len()).filter(|index| !has_key(shell, *index)).collect();
        let in_use = usize::from(shell.config.voice.provider == "elevenlabs");
        let only = missing.len() + 1 == VOICE_PROVIDERS.len();

        let (y, _) = caption(p, ui, (x, y, w), "Voice provider", None);
        let mut group = Group::open(p, "voices", (x, y, w));
        for (index, (key, name, about)) in VOICE_PROVIDERS.iter().enumerate() {
            if !has_key(shell, index) {
                continue;
            }
            let used = index == in_use || only;
            let row = group.row(p, (name, if used { "Used for calls" } else { about }), 180.0);
            if icon_at(p, ui, row, icon::TRASH).1 {
                remove_voice(&mut shell.config.voice, index);
                changed = true;
            }
            let label = "Use for calls";
            let at = at_right(row, button_width(p, label), 32.0);
            if !used && button(p, ui, at, label, ButtonStyle::Soft, true) {
                (*key).clone_into(&mut shell.config.voice.provider);
                changed = true;
            }
        }
        match self.adding {
            Adding::PickVoice => {
                for index in &missing {
                    let (_, name, about) = VOICE_PROVIDERS[*index];
                    if group.leads(p, ui, (name, ""), about, None) {
                        self.add(Adding::Voice(*index));
                    }
                }
            }
            Adding::Voice(index) => {
                let (_, name, _) = VOICE_PROVIDERS[index.min(VOICE_PROVIDERS.len() - 1)];
                let form = self.form(p, &mut group, 154.0, PAD);
                let ink = p.theme.text;
                p.label(name, theme::LABEL, form.x + PAD, form.y + 16.0, ink);
                let field = Rect::new(form.x + PAD, form.y + 44.0, form.w - 2.0 * PAD, 42.0);
                self.field(p, ui, KEY, field, "API key");
                let typed = self.fields.text(KEY).trim().to_owned();
                match self.ends(p, ui, form, "Add", !typed.is_empty()) {
                    Some(Ends::Done) => {
                        add_voice(&mut shell.config.voice, index, typed);
                        changed = true;
                        self.add(Adding::Nothing);
                    }
                    Some(Ends::Left) => self.add(Adding::Nothing),
                    None => {}
                }
            }
            _ => {
                if missing.len() == VOICE_PROVIDERS.len() {
                    group.quiet(p, "None yet. With one, you can call an agent from the top bar of its sessions.");
                }
                if !missing.is_empty() && group.add(p, ui, "Add a voice provider", PAD) {
                    // With one left to add there is nothing to choose.
                    self.add(if missing.len() == 1 { Adding::Voice(missing[0]) } else { Adding::PickVoice });
                }
            }
        }
        let mut y = group.close(p, ui);
        if missing.len() < VOICE_PROVIDERS.len() {
            // With a speech model on this computer a call need not listen through its provider.
            if shell.speech.installed.iter().any(|model| *model == shell.config.speech.model) {
                let mut group = Group::open(p, "listens", (x, y + UNDER, w));
                let about = "With your dictation model: your voice stays here, and it costs nothing.";
                if group.switch(p, ui, ("Listen on this computer", about), shell.config.speech.calls) {
                    shell.config.speech.calls = !shell.config.speech.calls;
                    changed = true;
                }
                y = group.close(p, ui);
            }
            y = note(p, (x, y + 12.0, w), "Use headphones: with speakers, an agent listens to itself.");
        }
        if changed {
            actions.push(Action::SaveConfig);
        }
        y
    }

    /// The MCP servers every agent has, then what each Claude account brings of its own.
    fn integrations(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> f32 {
        let mut changed = false;
        let (y, _) = caption(p, ui, (x, y, w), "For every agent", None);
        let mut group = Group::open(p, "servers", (x, y, w));
        let mut remove = None;
        for (index, server) in shell.config.mcp.iter_mut().enumerate() {
            let target = if server.url.is_empty() { &server.command } else { &server.url };
            let row = group.row(p, (&server.name, target), 100.0);
            let at = (row.right() - PAD - 38.0 - 34.0, row.y + (row.h - 22.0) * 0.5);
            if toggle(p, ui, at, server.enabled, &server.name) {
                server.enabled = !server.enabled;
                changed = true;
            }
            if icon_at(p, ui, row, icon::TRASH).1 {
                remove = Some(index);
            }
        }
        if let Some(index) = remove {
            shell.config.mcp.remove(index);
            changed = true;
        }
        if let Adding::Mcp(remote) = self.adding {
            changed |= self.add_server(p, ui, &mut group, remote, shell);
        } else {
            if shell.config.mcp.is_empty() {
                group.quiet(p, "MCP servers let agents reach your files, your tracker or your mail.");
            }
            if group.add(p, ui, "Add an MCP server", PAD) {
                self.add(Adding::Mcp(false));
            }
        }
        let y = group.close(p, ui);
        if changed {
            actions.push(Action::SaveConfig);
        }
        Self::claude_servers(p, ui, (x, y + UNDER, w), shell, actions)
    }

    /// The form an MCP server is added with. Returns whether one was.
    fn add_server(&mut self, p: &mut Painter, ui: &mut Ui, group: &mut Group, remote: bool, shell: &mut Shell) -> bool {
        let form = self.form(p, group, 324.0, PAD);
        let (x, w) = (form.x + PAD, form.w - 2.0 * PAD);
        let mut at = x;
        for (is_remote, label) in [(false, "Runs on this computer"), (true, "At an address")] {
            let width = p.layout(label, theme::SMALL, None).width() + 26.0;
            if chip(p, ui, Rect::new(at, form.y + PAD, width, 30.0), label, remote == is_remote) {
                self.adding = Adding::Mcp(is_remote);
            }
            at += width + 8.0;
        }
        self.field(p, ui, NAME, Rect::new(x, form.y + 60.0, w, 42.0), "Name, e.g. files");
        let (target, vars) = if remote {
            ("Address, e.g. https://mcp.example.com/mcp", "Headers, one NAME=value per line (optional)")
        } else {
            (
                "Command, e.g. npx -y @modelcontextprotocol/server-filesystem C:\\notes",
                "Environment, one NAME=value per line (optional)",
            )
        };
        self.field(p, ui, URL, Rect::new(x, form.y + 112.0, w, 42.0), target);
        self.field(p, ui, VARS, Rect::new(x, form.y + 164.0, w, 96.0), vars);
        let (name, target) = (self.fields.text(NAME).trim().to_owned(), self.fields.text(URL).trim().to_owned());
        let taken = shell.config.mcp.iter().any(|server| server.name == name);
        let there = if remote { target.starts_with("http") } else { !target.is_empty() };
        match self.ends(p, ui, form, "Add server", !name.is_empty() && !taken && there) {
            Some(Ends::Left) => self.add(Adding::Nothing),
            Some(Ends::Done) => {
                let vars = self.fields.text(VARS).trim().to_owned();
                let (command, url) = if remote { (String::new(), target) } else { (target, String::new()) };
                shell.config.mcp.push(McpServer { name, command, url, vars, enabled: true });
                self.add(Adding::Nothing);
                return true;
            }
            None => {}
        }
        false
    }

    /// What Claude Code gives each Claude account's sessions besides the
    /// servers above: the connectors added on claude.ai and the servers set
    /// up in Claude Code itself. Only shown, never changed: they are the
    /// account's. Claude Code is asked once the page is first shown.
    fn claude_servers(
        p: &mut Painter,
        ui: &mut Ui,
        (x, mut y, w): (f32, f32, f32),
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> f32 {
        const MANAGE: &str = "https://claude.ai/customize/connectors";
        let t = p.theme;
        let accounts: Vec<Connection> = shell
            .config
            .all_connections()
            .into_iter()
            .filter(|connection| connection.kind == ConnectionKind::ClaudeAgent)
            .collect();
        if accounts.is_empty() {
            return y - UNDER;
        }
        let loading = shell.connectors.values().any(|connectors| matches!(connectors, Connectors::Loading));
        for (index, connection) in accounts.iter().enumerate() {
            let known = shell.connectors.get(&connection.id).cloned();
            if known.is_none() {
                shell.connectors.insert(connection.id.clone(), Connectors::Loading);
                actions.push(Action::ProbeConnectors(Box::new(connection.clone())));
            }
            let again = (index == 0).then_some(("Check again", !loading));
            let (top, clicked) = caption(p, ui, (x, y, w), &format!("Only on {}", connection.name), again);
            if clicked {
                shell.connectors.clear();
            }
            let mut group = Group::open(p, &format!("connectors {}", connection.id), (x, top, w));
            let servers = match known {
                Some(Connectors::Ready(servers)) => servers,
                Some(Connectors::Failed(problem)) => {
                    group.quiet(p, &problem);
                    Vec::new()
                }
                _ => {
                    group.quiet(p, "Asking Claude Code…");
                    Vec::new()
                }
            };
            // What agents can use, or are kept from by a failure, gets a row; the rest a line.
            let (listed, waiting): (Vec<&ClaudeMcpServer>, Vec<&ClaudeMcpServer>) =
                servers.iter().partition(|server| matches!(server.status.as_str(), "connected" | "pending" | "failed"));
            for server in &listed {
                let name = server.name.strip_prefix("claude.ai ").unwrap_or(&server.name);
                let kind = if server.source == "claudeai" { "claude.ai" } else { "Claude Code" };
                let (state, detail, ink) = match server.status.as_str() {
                    "connected" if server.tools == 1 => ("1 tool".to_owned(), kind.to_owned(), t.text_muted),
                    "connected" => (format!("{} tools", server.tools), kind.to_owned(), t.text_muted),
                    "pending" => ("Connecting…".to_owned(), kind.to_owned(), t.text_muted),
                    _ if server.error.is_empty() => ("Failed".to_owned(), kind.to_owned(), t.danger),
                    _ => ("Failed".to_owned(), format!("{kind} · {}", server.error.trim()), t.danger),
                };
                let row = group.row(p, (name, &detail), 110.0);
                let state = p.layout(&state, theme::ROW_NOTE, None);
                p.text(&state, row.right() - PAD - state.width(), row.y + (row.h - state.height()) * 0.5, ink);
            }
            let names = |status: &str| -> Vec<&str> {
                waiting
                    .iter()
                    .filter(|server| server.status == status)
                    .map(|server| server.name.strip_prefix("claude.ai ").unwrap_or(&server.name))
                    .collect()
            };
            let (sign_in, off) = (names("needs-auth"), names("disabled"));
            if !sign_in.is_empty() {
                let words = ("Not connected yet", &*sign_in.join(", "));
                if group.button(p, ui, words, ("Connect on claude.ai", ButtonStyle::Soft)) {
                    actions.push(Action::OpenLink(MANAGE.to_owned()));
                }
            }
            if !off.is_empty() {
                group.row(p, ("Turned off", &off.join(", ")), 0.0);
            }
            if matches!(shell.connectors.get(&connection.id), Some(Connectors::Ready(servers)) if servers.is_empty()) {
                group.quiet(p, "No connectors or servers.");
            }
            y = group.close(p, ui) + UNDER;
        }
        note(
            p,
            (x, y - UNDER + 12.0, w),
            "What you added on claude.ai and in Claude Code itself, which that account's agents have too.",
        )
    }
}

/// How a form was ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ends {
    /// With what it asked for.
    Done,
    /// Without.
    Left,
}

/// A small picture of the app in the colours `t`, in `rect` with an `edge`: the open agent and its sessions on
/// a sheet, a message of the user's, a reply, and the message box.
fn preview(p: &mut Painter, rect: Rect, t: &Palette, edge: crate::paint::Color) {
    let line = |p: &mut Painter, x: f32, y: f32, w: f32, ink| p.rect(Rect::new(x, y, w, 3.0), ink, 1.5);
    p.bordered(rect, t.panel, theme::RADIUS, 1.0, edge);
    let (gap, side) = (6.0, (rect.w * 0.27).round());
    // The agents: the open one with its sessions, and two more.
    let sheet = Rect::new(rect.x + gap, rect.y + gap + 2.0, side, (rect.h * 0.42).round());
    p.rect(sheet, t.sheet, 4.0);
    p.rect(Rect::new(sheet.x + 4.0, sheet.y + 4.0, 7.0, 7.0), t.accent, 3.5);
    line(p, sheet.x + 14.0, sheet.y + 6.0, sheet.w - 22.0, t.text_muted);
    p.rect(Rect::new(sheet.x + 3.0, sheet.y + 16.0, sheet.w - 6.0, 9.0), t.current(), 2.5);
    line(p, sheet.x + 7.0, sheet.y + 19.0, sheet.w - 18.0, t.text);
    line(p, sheet.x + 7.0, sheet.y + 31.0, sheet.w - 20.0, t.text_faint);
    for (index, share) in [0.7, 0.5].into_iter().enumerate() {
        let y = sheet.bottom() + 8.0 + index as f32 * 12.0;
        p.rect(Rect::new(sheet.x + 4.0, y, 7.0, 7.0), t.text_faint, 3.5);
        line(p, sheet.x + 14.0, y + 2.0, (sheet.w - 18.0) * share, t.text_faint);
    }
    // The conversation.
    let left = sheet.right() + gap;
    let canvas = Rect::new(left, rect.y + gap + 2.0, rect.right() - gap - left, rect.h - 2.0 * gap - 2.0);
    p.rect(canvas, t.bg, 5.0);
    let (x, w) = (canvas.x + 9.0, canvas.w - 18.0);
    let said = Rect::new(x + w * 0.45, canvas.y + 9.0, w * 0.55, 13.0);
    p.rect(said, t.bubble(), 4.0);
    line(p, said.x + 6.0, said.y + 5.0, said.w - 12.0, t.text);
    line(p, x, canvas.y + 31.0, w * 0.85, t.text);
    line(p, x, canvas.y + 39.0, w * 0.6, t.text_muted);
    let write = Rect::new(x, canvas.bottom() - 25.0, w, 18.0);
    p.bordered(write, t.surface, 5.0, 1.0, t.border_strong);
    p.rect(Rect::new(write.right() - 14.0, write.y + 4.0, 10.0, 10.0), t.accent, 5.0);
}

#[cfg(test)]
mod tests {
    use super::super::providers::preset;
    use super::*;

    #[test]
    fn only_the_fields_on_screen_take_the_keyboard() {
        let mut settings = Settings::new(Tab::Providers);
        assert!(settings.visible().is_empty());
        settings.commit("lost");
        settings.add(Adding::Provider(preset("OpenRouter")));
        assert_eq!(settings.visible(), [KEY], "a known provider only needs its key");
        settings.commit("sk-or");
        assert_eq!((settings.fields.text(KEY), settings.fields.text(NAME)), ("sk-or", ""));
        settings.add(Adding::Provider(CUSTOM));
        assert_eq!(settings.visible(), [NAME, URL, KEY]);
        assert_eq!(settings.fields.text(KEY), "", "what was typed for another provider is gone");
        settings.tab = Tab::Integrations;
        settings.add(Adding::Mcp(true));
        assert_eq!((settings.visible(), settings.fields.focused()), (vec![NAME, URL, VARS], NAME));
    }

    #[test]
    fn only_the_first_voice_provider_added_is_the_one_calls_use() {
        let mut voice = VoiceSettings::default();
        add_voice(&mut voice, 1, "eleven".into());
        assert_eq!(voice.provider, "elevenlabs", "the first one added");
        add_voice(&mut voice, 0, "fish".into());
        assert_eq!(voice.fish_key.as_deref(), Some("fish"));
        assert_eq!(voice.provider, "elevenlabs", "another one added waits for \"Use for calls\"");
    }

    #[test]
    fn calls_go_on_with_the_voice_provider_that_is_left() {
        let mut voice = VoiceSettings::default();
        add_voice(&mut voice, 0, "fish".into());
        add_voice(&mut voice, 1, "eleven".into());
        // The one not in use goes: nothing changes for calls.
        remove_voice(&mut voice, 1);
        assert_eq!((voice.provider.as_str(), voice.elevenlabs_key.as_deref()), ("fish", None));
        // The one in use goes: the other, which the page then shows as used, is the one a call asks for.
        add_voice(&mut voice, 1, "eleven".into());
        remove_voice(&mut voice, 0);
        assert_eq!((voice.provider.as_str(), voice.fish_key.as_deref()), ("elevenlabs", None));
        // The last one goes: what was in use stays the choice for when its key is added again.
        remove_voice(&mut voice, 1);
        assert_eq!((voice.provider.as_str(), voice.elevenlabs_key.as_deref()), ("elevenlabs", None));
    }
}
