//! The skills settings page: the skills every agent has, and the
//! repositories they come from. A repository opens in the page's place,
//! with what it offers grouped by plugin and an Install button on each skill;
//! a plugin its marketplace lists from another repository opens on top of it.

#![expect(clippy::many_single_char_names, reason = "p, t, x, y and w are the drawing code's names everywhere")]

use std::collections::{HashMap, HashSet};

use arboard::Clipboard;
use atroxabot_core::skills::{Catalog, Job, Record, Report, Skill, Source, Standing};
use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::CursorIcon;

use super::Shell;
use super::place::Line;
use super::settings::Settings;
use super::widgets::row;
use crate::app::Action;
use crate::editor::Editor;
use crate::form::Fields;
use crate::paint::{Painter, Rect, fade};
use crate::theme;
use crate::ui::{ButtonStyle, Ui, button, icon, icon_button, id};

/// A row's height, and the space between rows.
const ROW: f32 = 58.0;
const STEP: f32 = 66.0;
/// What the row of an installed skill says once its repository no longer offers it, and the room that takes.
const GONE: &str = "No longer in its repository";
const GONE_ROOM: f32 = 180.0;
/// A repository offering more skills than this gets a filter.
const FILTER_FROM: usize = 8;
/// How wide the button is that installs or updates all there is.
const ALL_W: f32 = 116.0;

/// Whether a skill or a plugin is one the filter's text, in small letters, asks for.
fn fits(wanted: &str, name: &str, description: &str) -> bool {
    wanted.is_empty() || name.to_lowercase().contains(wanted) || description.to_lowercase().contains(wanted)
}

/// The library as the interface knows it.
#[derive(Default)]
pub(super) struct SkillsView {
    /// The installed skills, by name.
    pub installed: Vec<Skill>,
    /// Where they came from, and the repositories.
    pub record: Record,
    /// What each repository offers, as far as it was fetched since the app started.
    pub catalogs: HashMap<Source, Fetched>,
    /// Skills being installed or removed, by name.
    busy: HashSet<String>,
    /// Jobs that answer with the library (a change, or reading it) not yet reported back.
    pending: usize,
    /// The repositories installed skills came from were looked at for updates.
    checked: bool,
}

/// A repository being read, or what came of it.
pub(super) enum Fetched {
    Loading,
    Ready(Box<Catalog>),
    Failed(String),
}

impl SkillsView {
    /// Starts `job`, keeping track of a change until it is reported.
    pub fn start(&mut self, job: Job, actions: &mut Vec<Action>) {
        match &job {
            Job::Fetch(source) => {
                self.catalogs.insert(source.clone(), Fetched::Loading);
            }
            Job::Install(skill, _) => {
                self.busy.insert(skill.name.clone());
                self.pending += 1;
            }
            Job::InstallAll(skills, _) => {
                self.busy.extend(skills.iter().map(|skill| skill.name.clone()));
                self.pending += 1;
            }
            Job::Remove(name) => {
                self.busy.insert(name.clone());
                self.pending += 1;
            }
            // Reading the library answers as a change does: counted, or its answer would end one still at work.
            Job::AddRepository(_) | Job::RemoveRepository(_) | Job::Load => self.pending += 1,
        }
        actions.push(Action::Skills(job));
    }

    /// Takes in what a job came to; returns a problem to tell the user about.
    pub fn report(&mut self, report: Report) -> Option<String> {
        match report {
            Report::Library { skills, record, problem } => {
                self.installed = skills;
                self.record = record;
                self.pending = self.pending.saturating_sub(1);
                if self.pending == 0 {
                    self.busy.clear();
                }
                problem
            }
            Report::Fetched { source, catalog } => {
                let fetched = match catalog {
                    Ok(catalog) => Fetched::Ready(catalog),
                    Err(e) => Fetched::Failed(e),
                };
                self.catalogs.insert(source, fetched);
                None
            }
        }
    }

    /// How the installed skill `name` stands in the repository it comes from, with that
    /// repository, once it was looked at: whether it has a newer version, or dropped the skill.
    fn standing(&self, name: &str) -> Option<(Standing<'_>, &Source)> {
        let origin = self.record.installed.get(name)?;
        match self.catalogs.get(&origin.source)? {
            Fetched::Ready(catalog) => Some((self.record.standing(name, &origin.source, catalog)?, &origin.source)),
            _ => None,
        }
    }

    /// The newer versions of installed skills their repositories have, by repository, leaving out
    /// what is being changed already.
    fn updates(&self) -> HashMap<Source, Vec<Skill>> {
        let mut updates: HashMap<Source, Vec<Skill>> = HashMap::new();
        for skill in self.installed.iter().filter(|skill| !self.busy.contains(&skill.name)) {
            if let Some((Standing::Newer(newer), source)) = self.standing(&skill.name) {
                updates.entry(source.clone()).or_default().push(newer.clone());
            }
        }
        updates
    }

    /// What of `catalog` (read from `source`) is there to install or update, of the skills `wanted`
    /// fits: each name once, as a click on its own row would install it.
    fn waiting(&self, source: &Source, catalog: &Catalog, wanted: &str) -> Vec<(Skill, Offer)> {
        let mut names = HashSet::new();
        catalog
            .skills()
            .filter(|skill| fits(wanted, &skill.name, &skill.description))
            .map(|skill| (skill, Offer::of(skill, source, self)))
            .filter(|(skill, offer)| offer.waits() && names.insert(skill.name.as_str()))
            .map(|(skill, offer)| (skill.clone(), offer))
            .collect()
    }

    /// Fetches, once, the repositories installed skills came from, to see whether they have updates.
    fn check_updates(&mut self, actions: &mut Vec<Action>) {
        if std::mem::replace(&mut self.checked, true) {
            return;
        }
        let sources: HashSet<Source> = self.record.installed.values().map(|origin| origin.source.clone()).collect();
        for source in sources {
            if !self.catalogs.contains_key(&source) {
                self.start(Job::Fetch(source), actions);
            }
        }
    }
}

/// The page's own state, while the settings are open.
pub(super) struct SkillsPage {
    /// The repositories opened, the one on screen last.
    open: Vec<Source>,
    /// A repository is being added.
    adding: bool,
    /// The address being typed.
    address: Fields,
    /// What the skills of the open repository are filtered by.
    filter: Fields,
    /// Which of the two has the keyboard.
    filtering: bool,
    /// Enter was pressed in the address: it is added on the next frame.
    submit: bool,
}

impl SkillsPage {
    pub fn new() -> Self {
        let field = || Fields::new([Editor::default()], [false]);
        Self { open: Vec::new(), adding: false, address: field(), filter: field(), filtering: false, submit: false }
    }

    /// Shows `source`'s page, as if it had been opened.
    #[cfg(test)]
    pub(super) fn show(&mut self, source: Source) {
        self.open.push(source);
    }

    /// Whether a field is on screen to type in.
    fn typing(&self) -> bool {
        if self.open.is_empty() { self.adding } else { self.filtering }
    }

    /// A key. Esc steps back (out of the field, then the repository);
    /// returns `true` when there is nothing left to step out of.
    pub fn key(&mut self, event: &KeyEvent, mods: ModifiersState, clipboard: &mut Option<Clipboard>) -> bool {
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                if self.open.pop().is_some() {
                    self.filter.replace(0, "");
                } else if self.adding {
                    self.adding = false;
                } else {
                    return true;
                }
            }
            _ if !self.typing() => {}
            Key::Named(NamedKey::Enter) if self.open.is_empty() => self.submit = true,
            _ if self.open.is_empty() => {
                self.address.key(event, mods, clipboard);
            }
            _ => {
                self.filter.key(event, mods, clipboard);
            }
        }
        false
    }

    /// The box that has the keyboard, if one is on screen.
    pub(super) fn line(&self) -> Option<Line> {
        self.typing().then_some(if self.open.is_empty() { Line::Address } else { Line::Filter })
    }

    /// Where an address is typed, or (`filter`) what narrows the skills.
    pub(super) fn editor(&mut self, filter: bool) -> &mut Editor {
        if filter { self.filter.editor(0) } else { self.address.editor(0) }
    }

    /// Text committed by an input method.
    pub fn commit(&mut self, text: &str) {
        if !self.typing() {
        } else if self.open.is_empty() {
            self.address.insert(text);
        } else {
            self.filter.insert(text);
        }
    }

    /// Where the caret is, for the input method's window.
    pub fn caret(&self) -> Option<Rect> {
        if !self.typing() {
            None
        } else if self.open.is_empty() {
            self.address.caret()
        } else {
            self.filter.caret()
        }
    }

    /// Draws the page at `(x, y)`, `w` wide; rows outside `visible` (top
    /// and bottom) are only counted. Returns where it ends.
    pub fn draw(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        visible: (f32, f32),
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> f32 {
        shell.skills.check_updates(actions);
        match self.open.last().cloned() {
            Some(source) => self.repository(p, ui, (x, y, w), visible, &source, shell, actions),
            None => self.library(p, ui, (x, y, w), shell, actions),
        }
    }

    /// Opens `source`, reading it unless it was read since the app started.
    fn open(&mut self, source: Source, view: &mut SkillsView, actions: &mut Vec<Action>) {
        if !matches!(view.catalogs.get(&source), Some(Fetched::Ready(_) | Fetched::Loading)) {
            view.start(Job::Fetch(source.clone()), actions);
        }
        self.open.push(source);
        self.filter.replace(0, "");
        self.filtering = false;
    }

    /// The page itself: the installed skills, then the repositories.
    fn library(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        let about = "Skills teach agents a kind of task: instructions, and the files they need, which an agent reads \
                     when a task calls for them. Every agent has the skills installed here, on every account and \
                     provider.";
        let mut y = title(p, (x, y, w), "Skills", about);
        p.label("Installed", theme::LABEL, x, y + 6.0, t.text);
        let view = &mut shell.skills;
        // Every update the repositories have, in one go: worth a button from two.
        let updates = view.updates();
        if updates.values().map(Vec::len).sum::<usize>() > 1
            && button(p, ui, Rect::new(x + w - ALL_W, y, ALL_W, 32.0), "Update all", ButtonStyle::Secondary, true)
        {
            for (source, skills) in updates {
                view.start(Job::InstallAll(skills, source), actions);
            }
        }
        y += 40.0;
        let mut job = None;
        for skill in &view.installed {
            let rect = Rect::new(x, y, w, ROW);
            let standing = view.standing(&skill.name);
            let room = match standing {
                Some((Standing::Newer(_), _)) => 150.0,
                Some((Standing::Gone, _)) => 60.0 + GONE_ROOM,
                _ => 60.0,
            };
            row(p, rect, (icon::SPARKLES, None), &skill.name, &skill.description, room);
            let busy = view.busy.contains(&skill.name);
            if busy {
                p.label("Working…", theme::SMALL, rect.right() - 92.0, rect.y + 20.0, t.text_faint);
            } else {
                match standing {
                    Some((Standing::Newer(newer), source)) => {
                        let at = Rect::new(rect.right() - 136.0, rect.y + 13.0, 84.0, 32.0);
                        if button(p, ui, at, "Update", ButtonStyle::Secondary, true) {
                            job = Some(Job::Install(Box::new(newer.clone()), source.clone()));
                        }
                    }
                    // Its repository dropped it: said beside the bin, which is the user's to press.
                    Some((Standing::Gone, _)) => {
                        let gone = p.layout(GONE, theme::SMALL, None);
                        p.text(&gone, rect.right() - 52.0 - gone.width(), rect.y + 20.0, t.text_faint);
                    }
                    _ => {}
                }
                if icon_button(p, ui, Rect::new(rect.right() - 40.0, rect.y + 15.0, 28.0, 28.0), icon::TRASH, true) {
                    job = Some(Job::Remove(skill.name.clone()));
                }
            }
            y += STEP;
        }
        if view.installed.is_empty() {
            y = Settings::empty(p, (x, y, w), "No skills yet. Install some from a repository.");
        }
        y += 18.0;

        if Settings::heading(p, ui, (x, y, w), "Repositories", (!self.adding).then_some("Add repository")) {
            self.adding = true;
            self.address.replace(0, "");
            self.address.focus(0);
        }
        y += 40.0;
        if self.adding {
            y = self.adding_card(p, ui, (x, y, w), view, &mut job);
        }
        let mut opened = None;
        for source in &view.record.repositories {
            let rect = Rect::new(x, y, w, ROW);
            let (name, detail) = match view.catalogs.get(source) {
                Some(Fetched::Ready(catalog)) => {
                    let count = catalog.skills().count();
                    let skills = if count == 1 { "1 skill".to_owned() } else { format!("{count} skills") };
                    (catalog.name.clone(), format!("{source} · {skills}"))
                }
                Some(Fetched::Loading) => (source.name(), format!("{source} · looking…")),
                Some(Fetched::Failed(_)) => (source.name(), format!("{source} · could not be read")),
                None => (source.name(), source.to_string()),
            };
            let trash = Rect::new(rect.right() - 40.0, rect.y + 15.0, 28.0, 28.0);
            let hovered = ui.hovered(rect) && !ui.hovered(trash);
            let hover = ui.anim(id(("repository", rect.y.to_bits())), f32::from(u8::from(hovered)));
            row(p, rect, (source_icon(source), None), &name, &detail, 90.0);
            p.bordered(rect, fade(t.hover, hover * 0.6), theme::RADIUS, 1.0, fade(t.border_focus, hover));
            icon::draw(p, icon::CHEVRON_RIGHT, (rect.right() - 62.0, rect.y + 29.0), 15.0, t.text_muted);
            if icon_button(p, ui, trash, icon::TRASH, true) {
                job = Some(Job::RemoveRepository(source.clone()));
            } else if hovered {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(rect) {
                    opened = Some(source.clone());
                }
            }
            y += STEP;
        }
        if let Some(job) = job {
            view.start(job, actions);
        }
        if let Some(source) = opened {
            self.open(source, view, actions);
        }
        Settings::note(
            p,
            (x, y + 2.0, w),
            "A repository can be a Claude Code plugin marketplace or any repository with SKILL.md files; on GitHub \
             it needs no Git. Agents on a Claude account load the library as a plugin, so its skills are also \
             called library:<name> there. A change reaches each agent's next session.",
        )
    }

    /// The card a repository is added with. Returns where what follows starts.
    fn adding_card(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        view: &SkillsView,
        job: &mut Option<Job>,
    ) -> f32 {
        let t = p.theme;
        let card = Rect::new(x, y, w, 138.0);
        p.bordered(card, t.surface, theme::RADIUS, 1.0, t.border_focus);
        let (cx, cw) = (card.x + 16.0, card.w - 32.0);
        let field = Rect::new(cx, card.y + 16.0, cw, 42.0);
        let layout = self.address.layout(p, 0, field.w);
        self.address.draw(0, p, ui, field, layout, "owner/repository, a Git address, or a folder", true);
        let typed = self.address.text(0).trim().to_owned();
        let parsed = Source::parse(&typed);
        let known = parsed.as_ref().is_ok_and(|source| view.record.repositories.contains(source));
        let problem = match &parsed {
            _ if typed.is_empty() => String::new(),
            Ok(_) if known => "That repository is on the list.".to_owned(),
            Ok(_) => String::new(),
            Err(e) => e.clone(),
        };
        p.label(&problem, theme::TINY, cx + 2.0, card.y + 66.0, t.text_faint);
        let at = card.y + card.h - 50.0;
        if button(p, ui, Rect::new(card.right() - 216.0, at, 84.0, 34.0), "Cancel", ButtonStyle::Ghost, true) {
            self.adding = false;
        } else if let Some(source) = parsed.ok().filter(|_| !known) {
            let add = Rect::new(card.right() - 124.0, at, 108.0, 34.0);
            if button(p, ui, add, "Add", ButtonStyle::Primary, true) || std::mem::take(&mut self.submit) {
                *job = Some(Job::AddRepository(source));
                self.adding = false;
            }
        } else {
            self.submit = false;
            button(p, ui, Rect::new(card.right() - 124.0, at, 108.0, 34.0), "Add", ButtonStyle::Primary, false);
        }
        y + card.h + 8.0
    }

    /// A repository's page: what it offers, to install.
    #[expect(clippy::too_many_arguments, reason = "the page's place, what is on screen, and what it shows")]
    fn repository(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        visible: (f32, f32),
        source: &Source,
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        let view = &mut shell.skills;
        if icon_button(p, ui, Rect::new(x - 6.0, y + 2.0, 30.0, 30.0), icon::CHEVRON_LEFT, true) {
            self.open.pop();
            self.filter.replace(0, "");
            return y;
        }
        let name = match view.catalogs.get(source) {
            Some(Fetched::Ready(catalog)) => catalog.name.clone(),
            _ => source.name(),
        };
        let loading = matches!(view.catalogs.get(source), Some(Fetched::Loading));
        let place = source.to_string();
        let top = y;
        let y = title(p, (x + 32.0, y, w - 80.0), &name, &place);
        // Reading it again sits by where it is read from.
        let width = p.layout(&place, theme::SMALL, None).width().min(w - 120.0);
        if icon_button(p, ui, Rect::new(x + 38.0 + width, top + 31.0, 26.0, 26.0), icon::REFRESH, !loading) {
            view.start(Job::Fetch(source.clone()), actions);
        }
        let (mut job, mut opened) = (None, None);
        // All it has to install or update, in one go (what the filter shows, once one is typed): from two.
        if let Some(Fetched::Ready(catalog)) = view.catalogs.get(source) {
            let wanted = self.filter.text(0).trim().to_lowercase();
            let waiting = view.waiting(source, catalog, &wanted);
            if waiting.len() > 1 {
                let offers: Vec<Offer> = waiting.iter().map(|(_, offer)| *offer).collect();
                let at = Rect::new(x + w - ALL_W, top + 28.0, ALL_W, 32.0);
                if button(p, ui, at, all_label(&offers, !wanted.is_empty()), ButtonStyle::Secondary, true) {
                    let skills = waiting.into_iter().map(|(skill, _)| skill).collect();
                    job = Some(Job::InstallAll(skills, source.clone()));
                }
            }
        }
        let end = match view.catalogs.get(source) {
            Some(Fetched::Ready(catalog)) => {
                self.offers(p, ui, (x, y, w), visible, (source, catalog), view, (&mut job, &mut opened))
            }
            Some(Fetched::Failed(problem)) => {
                let text = p.layout(problem, theme::SMALL, Some(w));
                p.text(&text, x, y, t.text_muted);
                let at = y + text.height() + 14.0;
                if button(p, ui, Rect::new(x, at, 108.0, 34.0), "Try again", ButtonStyle::Secondary, true) {
                    job = Some(Job::Fetch(source.clone()));
                }
                at + 34.0
            }
            _ => {
                p.label("Looking in the repository…", theme::SMALL, x, y, t.text_faint);
                y + 30.0
            }
        };
        if let Some(job) = job {
            view.start(job, actions);
        }
        if let Some(source) = opened {
            self.open(source, view, actions);
        }
        end
    }

    /// What a repository offers: its skills by plugin, then the plugins it
    /// lists from elsewhere. Sets the job a click asked for, or the
    /// repository to open. Returns where it ends.
    #[expect(clippy::too_many_arguments, reason = "the page's place, what is on screen, and what it shows")]
    fn offers(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, mut y, w): (f32, f32, f32),
        visible: (f32, f32),
        (source, catalog): (&Source, &Catalog),
        view: &SkillsView,
        (job, opened): (&mut Option<Job>, &mut Option<Source>),
    ) -> f32 {
        let t = p.theme;

        // A filter, once there is much to look through.
        let count = catalog.skills().count() + catalog.elsewhere.len();
        if count > FILTER_FROM {
            let field = Rect::new(x, y, w, 40.0);
            icon::draw(p, icon::SEARCH, (field.x + 18.0, field.y + 20.0), 15.0, t.text_faint);
            let inner = Rect::new(field.x + 26.0, field.y, field.w - 26.0, field.h);
            if ui.pressed {
                self.filtering = ui.hovered(field);
            }
            let layout = self.filter.layout(p, 0, inner.w);
            p.bordered(field, t.bg, theme::RADIUS_SM, 1.0, if self.filtering { t.border_focus } else { t.border });
            self.filter.draw(0, p, ui, inner, layout, "Filter by name or description", true);
            y += 56.0;
        }
        let wanted = self.filter.text(0).trim().to_lowercase();
        let fits = |name: &str, description: &str| fits(&wanted, name, description);
        let shown = |y: f32| y + ROW >= visible.0 && y <= visible.1;
        let mut shown_any = false;
        for group in &catalog.groups {
            let skills: Vec<&Skill> =
                group.skills.iter().filter(|skill| fits(&skill.name, &skill.description)).collect();
            if skills.is_empty() {
                continue;
            }
            shown_any = true;
            if !group.name.is_empty() {
                y = group_heading(p, (x, y, w), &group.name, &group.description);
            }
            for skill in skills {
                if shown(y) {
                    let rect = Rect::new(x, y, w, ROW);
                    row(p, rect, (icon::SPARKLES, None), &skill.name, &skill.description, 130.0);
                    if let Some(wanted) = offered(p, ui, rect, skill, source, view) {
                        *job = Some(wanted);
                    }
                }
                y += STEP;
            }
            y += 10.0;
        }
        let elsewhere: Vec<_> =
            catalog.elsewhere.iter().filter(|plugin| fits(&plugin.name, &plugin.description)).collect();
        if !elsewhere.is_empty() {
            shown_any = true;
            y = group_heading(
                p,
                (x, y, w),
                "In other repositories",
                "Plugins this marketplace lists from elsewhere. Open one to see its skills.",
            );
            for plugin in elsewhere {
                if shown(y) {
                    let rect = Rect::new(x, y, w, ROW);
                    row(p, rect, (source_icon(&plugin.source), None), &plugin.name, &plugin.description, 100.0);
                    let at = Rect::new(rect.right() - 92.0, rect.y + 13.0, 80.0, 32.0);
                    if button(p, ui, at, "Open", ButtonStyle::Secondary, true) {
                        *opened = Some(plugin.source.clone());
                    }
                }
                y += STEP;
            }
        }
        if !shown_any {
            let text = if wanted.is_empty() { "No skills here." } else { "Nothing fits the filter." };
            p.label(text, theme::SMALL, x, y, t.text_faint);
            y += 30.0;
        }
        y
    }
}

/// How a skill a repository offers stands with the library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Offer {
    /// It can be installed.
    Install,
    /// It is installed from here, and the repository has another version of it.
    Update,
    /// It is installed from here as the repository has it.
    Installed,
    /// Another skill has its name.
    Taken,
    /// It is being installed or removed.
    Busy,
}

impl Offer {
    /// How `skill`, offered by `source`, stands.
    fn of(skill: &Skill, source: &Source, view: &SkillsView) -> Self {
        let origin = view.record.installed.get(&skill.name);
        let installed = view.installed.iter().any(|kept| kept.name == skill.name);
        // The one installed from here: where it was, or (moved within the repository) what it is found as now.
        let moved = matches!(view.standing(&skill.name), Some((Standing::Newer(newer), from)) if from == source && newer.path == skill.path);
        let mine = moved || origin.is_some_and(|origin| origin.source == *source && origin.path == skill.path);
        if view.busy.contains(&skill.name) {
            Self::Busy
        } else if installed && mine && origin.is_some_and(|origin| origin.digest == skill.digest) {
            Self::Installed
        } else if installed && mine {
            Self::Update
        } else if installed {
            Self::Taken
        } else {
            Self::Install
        }
    }

    /// Whether installing it is something to do.
    fn waits(self) -> bool {
        matches!(self, Self::Install | Self::Update)
    }
}

/// What "all" of the skills that wait is called on its button: installing, unless every one is an update.
fn all_label(waiting: &[Offer], filtered: bool) -> &'static str {
    match (waiting.iter().all(|offer| *offer == Offer::Update), filtered) {
        (true, false) => "Update all",
        (true, true) => "Update these",
        (false, false) => "Install all",
        (false, true) => "Install these",
    }
}

/// The control at the right of a skill a repository offers: Install, or
/// what stands in its way. Returns the job a click asked for.
fn offered(p: &mut Painter, ui: &mut Ui, rect: Rect, skill: &Skill, source: &Source, view: &SkillsView) -> Option<Job> {
    let t = p.theme;
    let at = Rect::new(rect.right() - 108.0, rect.y + 13.0, 96.0, 32.0);
    let quiet = |p: &mut Painter, glyph: Option<char>, text: &str| {
        let width = p.layout(text, theme::SMALL, None).width();
        let right = rect.right() - 16.0;
        p.label(text, theme::SMALL, right - width, rect.y + 20.0, t.text_faint);
        if let Some(glyph) = glyph {
            icon::draw(p, glyph, (right - width - 12.0, rect.y + 29.0), 14.0, t.text_faint);
        }
    };
    let label = match Offer::of(skill, source, view) {
        Offer::Busy => {
            quiet(p, None, "Working…");
            return None;
        }
        Offer::Installed => {
            quiet(p, Some(icon::CHECK), "Installed");
            return None;
        }
        Offer::Taken => {
            quiet(p, None, "Name taken");
            return None;
        }
        Offer::Update => "Update",
        Offer::Install => "Install",
    };
    button(p, ui, at, label, ButtonStyle::Secondary, true)
        .then(|| Job::Install(Box::new(skill.clone()), source.clone()))
}

/// The icon of where a repository is.
fn source_icon(source: &Source) -> char {
    match source {
        Source::Folder { .. } => icon::FOLDER,
        Source::GitHub { .. } | Source::Git { .. } => icon::BRANCH,
    }
}

/// A page's title and what it is for. Returns where what follows starts.
fn title(p: &mut Painter, (x, y, w): (f32, f32, f32), title: &str, about: &str) -> f32 {
    let t = p.theme;
    let mut heading = p.layout(title, theme::TITLE, None);
    heading.truncate(p.fonts, w);
    p.text(&heading, x, y, t.text);
    let about = p.layout(about, theme::SMALL, Some(w - 40.0));
    p.text(&about, x, y + 36.0, t.text_muted);
    y + 36.0 + about.height() + 26.0
}

/// A plugin's name over what it is for. Returns where its skills start.
fn group_heading(p: &mut Painter, (x, y, w): (f32, f32, f32), name: &str, description: &str) -> f32 {
    let t = p.theme;
    p.label(name, theme::LABEL, x, y + 4.0, t.text);
    let mut y = y + 26.0;
    if !description.is_empty() {
        let text = p.layout(description, theme::TINY, Some(w));
        p.text(&text, x, y, t.text_muted);
        y += text.height() + 4.0;
    }
    y + 8.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(name: &str, digest: &str) -> Skill {
        Skill { name: name.into(), path: format!("skills/{name}"), digest: digest.into(), ..Skill::default() }
    }

    #[test]
    fn updates_follow_the_repository_a_skill_came_from() {
        let mut view = SkillsView::default();
        let source = Source::parse("me/skills").unwrap();
        let mut actions = Vec::new();
        view.start(Job::Install(Box::new(skill("pdf", "1")), source.clone()), &mut actions);
        assert!(view.busy.contains("pdf") && matches!(actions[..], [Action::Skills(Job::Install(..))]));
        let mut record = Record::default();
        let origin =
            atroxabot_core::skills::Origin { source: source.clone(), path: "skills/pdf".into(), digest: "1".into() };
        record.installed.insert("pdf".into(), origin);
        assert_eq!(view.report(Report::Library { skills: vec![skill("pdf", "1")], record, problem: None }), None);
        assert!(view.busy.is_empty(), "the change came back");
        assert!(view.standing("pdf").is_none(), "its repository was not looked at");

        // Looking at the repositories of installed skills happens once.
        view.check_updates(&mut actions);
        view.check_updates(&mut actions);
        assert_eq!(actions.len(), 2);
        let newer = Catalog {
            groups: vec![atroxabot_core::skills::Group { skills: vec![skill("pdf", "2")], ..Default::default() }],
            ..Catalog::default()
        };
        view.report(Report::Fetched { source: source.clone(), catalog: Ok(Box::new(newer)) });
        let Some((Standing::Newer(newer), from)) = view.standing("pdf") else { panic!("no update") };
        assert_eq!((newer.digest.as_str(), from), ("2", &source));

        // The repository drops the skill: said on its row, where the bin is.
        view.report(Report::Fetched { source: source.clone(), catalog: Ok(Box::default()) });
        assert_eq!(view.standing("pdf"), Some((Standing::Gone, &source)));
    }

    #[test]
    fn all_a_repository_has_to_install_is_one_job() {
        let mut view = SkillsView::default();
        let source = Source::parse("me/skills").unwrap();
        let other = Source::parse("you/skills").unwrap();
        let origin = |source: &Source, name: &str, digest: &str| atroxabot_core::skills::Origin {
            source: source.clone(),
            path: format!("skills/{name}"),
            digest: digest.into(),
        };
        // Installed: pdf as the repository has it, docx behind it, and a csv that came from elsewhere.
        view.installed = vec![skill("pdf", "1"), skill("docx", "1"), skill("csv", "1")];
        view.record.installed.insert("pdf".into(), origin(&source, "pdf", "1"));
        view.record.installed.insert("docx".into(), origin(&source, "docx", "1"));
        view.record.installed.insert("csv".into(), origin(&other, "csv", "1"));
        let group = |skills: Vec<Skill>| atroxabot_core::skills::Group { skills, ..Default::default() };
        let mut twice = skill("xlsx", "9");
        twice.path = "more/xlsx".into();
        let catalog = Catalog {
            groups: vec![
                group(vec![skill("pdf", "1"), skill("docx", "2"), skill("csv", "5"), skill("xlsx", "1")]),
                group(vec![twice, skill("slides", "1")]),
            ],
            ..Catalog::default()
        };
        view.catalogs.insert(source.clone(), Fetched::Ready(Box::new(catalog.clone())));
        let names = |waiting: &[(Skill, Offer)]| -> Vec<(String, Offer)> {
            waiting.iter().map(|(skill, offer)| (skill.name.clone(), *offer)).collect()
        };
        // What is installed already and a name another skill has are left be; a name comes once.
        let waiting = view.waiting(&source, &catalog, "");
        let expected = [("docx", Offer::Update), ("xlsx", Offer::Install), ("slides", Offer::Install)];
        assert_eq!(names(&waiting), expected.map(|(name, offer)| (name.to_owned(), offer)));
        assert_eq!(waiting[1].0.path, "skills/xlsx", "the first of a name, as its own row would install");
        assert_eq!(all_label(&[Offer::Update, Offer::Install], false), "Install all");
        assert_eq!(all_label(&[Offer::Update, Offer::Update], false), "Update all");
        // A filter narrows it to what is shown, and the button says so.
        assert_eq!(names(&view.waiting(&source, &catalog, "sli")), [("slides".to_owned(), Offer::Install)]);
        assert_eq!(all_label(&[Offer::Install], true), "Install these");

        // Started, it is one job, and each of its skills is at work until it comes back.
        let mut actions = Vec::new();
        let skills: Vec<Skill> = waiting.into_iter().map(|(skill, _)| skill).collect();
        view.start(Job::InstallAll(skills, source.clone()), &mut actions);
        assert!(matches!(&actions[..], [Action::Skills(Job::InstallAll(skills, _))] if skills.len() == 3));
        assert!(["docx", "xlsx", "slides"].iter().all(|name| view.busy.contains(*name)));
        assert!(view.waiting(&source, &catalog, "").is_empty() && view.updates().is_empty(), "nothing twice");
        let record = view.record.clone();
        view.report(Report::Library { skills: view.installed.clone(), record, problem: None });
        assert!(view.busy.is_empty());
        // The updates of the installed skills, by the repository each came from.
        let updates = view.updates();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[&source].iter().map(|skill| skill.digest.as_str()).collect::<Vec<_>>(), ["2"]);
    }

    #[test]
    fn the_library_read_at_start_does_not_end_a_change_at_work() {
        let mut view = SkillsView::default();
        let source = Source::parse("me/skills").unwrap();
        let mut actions = Vec::new();
        view.start(Job::Load, &mut actions);
        view.start(Job::Install(Box::new(skill("pdf", "1")), source), &mut actions);
        let library = || Report::Library { skills: Vec::new(), record: Record::default(), problem: None };
        view.report(library());
        assert!(view.busy.contains("pdf"), "what was read is not what is being installed");
        view.report(library());
        assert!(view.busy.is_empty(), "the change came back");
    }

    #[test]
    fn typing_goes_to_the_field_on_screen() {
        let mut page = SkillsPage::new();
        page.adding = true;
        assert!(page.typing());
        page.commit("me/skills");
        assert_eq!(page.address.text(0), "me/skills");
        page.open.push(Source::parse("me/skills").unwrap());
        assert!(!page.typing(), "the filter takes the keyboard only once clicked");
        page.commit("lost");
        assert_eq!(page.filter.text(0), "");
    }
}
