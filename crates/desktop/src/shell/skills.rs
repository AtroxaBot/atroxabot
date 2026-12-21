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

use super::Shell;
use super::group::{Group, PAD, UNDER, at_right, button_width, caption, icon_at, note, seen};
use super::place::Line;
use super::settings::{Ends, Settings};
use crate::app::Action;
use crate::editor::Editor;
use crate::form::Fields;
use crate::paint::{Painter, Rect};
use crate::theme;
use crate::tip::Tip;
use crate::ui::{ButtonStyle, Ui, button, icon, icon_button, id};

/// What the row of an installed skill says once its repository no longer offers it.
const GONE: &str = "No longer in its repository";
/// A repository offering more skills than this gets a filter.
const FILTER_FROM: usize = 8;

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

    /// What the repository on screen is called, while one is open.
    pub(super) fn repository_name(&self, view: &SkillsView) -> Option<String> {
        let source = self.open.last()?;
        Some(match view.catalogs.get(source) {
            Some(Fetched::Ready(catalog)) => catalog.name.clone(),
            _ => source.name(),
        })
    }

    /// Goes back from the repository on screen to where it was opened.
    pub(super) fn back(&mut self) {
        self.open.pop();
        self.filter.replace(0, "");
        self.filtering = false;
    }

    /// How many repositories are open, one from another.
    pub(super) fn depth(&self) -> usize {
        self.open.len()
    }

    /// Draws the page at `(x, y)`, `w` wide. Returns where it ends.
    pub fn draw(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        at: (f32, f32, f32),
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> f32 {
        shell.skills.check_updates(actions);
        match self.open.last().cloned() {
            Some(source) => self.repository(p, ui, at, &source, shell, actions),
            None => self.library(p, ui, at, shell, actions),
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
        let view = &mut shell.skills;
        // Every update the repositories have, in one go: worth a button from two.
        let updates = view.updates();
        let many = updates.values().map(Vec::len).sum::<usize>() > 1;
        let (y, clicked) = caption(p, ui, (x, y, w), "Installed", many.then_some(("Update all", true)));
        if clicked {
            for (source, skills) in updates {
                view.start(Job::InstallAll(skills, source), actions);
            }
        }
        let mut job = None;
        let mut group = Group::open(p, "skills", (x, y, w));
        for skill in &view.installed {
            job = installed(p, ui, &mut group, skill, view).or(job);
        }
        if view.installed.is_empty() {
            group.quiet(p, "A skill teaches every agent a kind of task. Install some from a repository.");
        }
        let y = group.close(p, ui) + UNDER;

        let (y, _) = caption(p, ui, (x, y, w), "Repositories", None);
        let mut group = Group::open(p, "repositories", (x, y, w));
        let mut opened = None;
        for source in &view.record.repositories {
            let (name, value) = match view.catalogs.get(source) {
                Some(Fetched::Ready(catalog)) => {
                    let count = catalog.skills().count();
                    let skills = if count == 1 { "1 skill".to_owned() } else { format!("{count} skills") };
                    (catalog.name.clone(), skills)
                }
                Some(Fetched::Loading) => (source.name(), "Looking…".to_owned()),
                Some(Fetched::Failed(_)) => (source.name(), "Could not be read".to_owned()),
                None => (source.name(), String::new()),
            };
            if group.leads(p, ui, (&name, &source.to_string()), &value, None) {
                opened = Some(source.clone());
            }
        }
        if self.adding {
            self.add_repository(p, ui, &mut group, view, &mut job);
        } else if group.add(p, ui, "Add a repository", PAD) {
            self.adding = true;
            self.address.replace(0, "");
            self.address.focus(0);
        }
        let y = group.close(p, ui);
        if let Some(job) = job {
            view.start(job, actions);
        }
        if let Some(source) = opened {
            self.open(source, view, actions);
        }
        note(p, (x, y + 12.0, w), "A change reaches each agent's next session.")
    }

    /// The form a repository is added with, on the sheet `group`.
    fn add_repository(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        group: &mut Group,
        view: &SkillsView,
        job: &mut Option<Job>,
    ) {
        let ink = p.theme.text_muted;
        let form = group.space(p, 150.0, PAD);
        let field = Rect::new(form.x + PAD, form.y + PAD, form.w - 2.0 * PAD, 42.0);
        let layout = self.address.layout(p, 0, field.w);
        self.address.draw(0, p, ui, field, layout, "owner/repository, a Git address, or a folder", true);
        let typed = self.address.text(0).trim().to_owned();
        let parsed = Source::parse(&typed);
        let known = parsed.as_ref().is_ok_and(|source| view.record.repositories.contains(source));
        let says = match &parsed {
            Err(e) if !typed.is_empty() => e.clone(),
            Ok(_) if known => "That repository is on the list.".to_owned(),
            _ => "A Claude Code plugin marketplace, or any repository with SKILL.md files.".to_owned(),
        };
        p.label(&says, theme::ROW_NOTE, field.x + 2.0, field.bottom() + 10.0, ink);
        let source = parsed.ok().filter(|_| !known);
        let entered = std::mem::take(&mut self.submit);
        match (Settings::form_ends(p, ui, form, "Add", source.is_some()), source) {
            (Some(Ends::Left), _) => self.adding = false,
            (ends, Some(source)) if entered || ends.is_some() => {
                *job = Some(Job::AddRepository(source));
                self.adding = false;
            }
            _ => {}
        }
    }

    /// A repository's page: where it is read from with what can be done with it, then what it offers.
    fn repository(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, y, w): (f32, f32, f32),
        source: &Source,
        shell: &mut Shell,
        actions: &mut Vec<Action>,
    ) -> f32 {
        const TALL: f32 = 30.0;
        let t = p.theme;
        let view = &mut shell.skills;
        let loading = matches!(view.catalogs.get(source), Some(Fetched::Loading));
        let (mut job, mut opened) = (None, None);
        let mut right = x + w;
        // All it has to install or update, in one go (what the filter shows, once one is typed): from two.
        if let Some(Fetched::Ready(catalog)) = view.catalogs.get(source) {
            let wanted = self.filter.text(0).trim().to_lowercase();
            let waiting = view.waiting(source, catalog, &wanted);
            if waiting.len() > 1 {
                let offers: Vec<Offer> = waiting.iter().map(|(_, offer)| *offer).collect();
                let label = all_label(&offers, !wanted.is_empty());
                let width = button_width(p, label);
                right -= width;
                if button(p, ui, Rect::new(right, y, width, TALL), label, ButtonStyle::Soft, true) {
                    let skills = waiting.into_iter().map(|(skill, _)| skill).collect();
                    job = Some(Job::InstallAll(skills, source.clone()));
                }
                right -= 8.0;
            }
        }
        // One the user added can be taken off the list; what was installed from it stays.
        let mut dropped = false;
        if view.record.repositories.contains(source) {
            let at = Rect::new(right - TALL, y, TALL, TALL);
            dropped = icon_button(p, ui, at, icon::TRASH, true);
            ui.tip(id("repository-drop"), at, || Tip::text("Take it off the list. Its skills stay installed"));
            right -= TALL + 2.0;
        }
        let at = Rect::new(right - TALL, y, TALL, TALL);
        if icon_button(p, ui, at, icon::REFRESH, !loading) {
            job = Some(Job::Fetch(source.clone()));
        }
        ui.tip(id("repository-again"), at, || Tip::text("Look again"));
        let mut place = p.layout(&source.to_string(), theme::ROW_NOTE, None);
        place.truncate(p.fonts, at.x - x - 12.0);
        p.text(&place, x + 2.0, y + (TALL - place.height()) * 0.5, t.text_muted);

        let y = y + TALL + 16.0;
        let end = match view.catalogs.get(source) {
            Some(Fetched::Ready(catalog)) => {
                self.offers(p, ui, (x, y, w), (source, catalog), view, (&mut job, &mut opened))
            }
            Some(Fetched::Failed(problem)) => {
                let end = note(p, (x, y, w), problem) + 14.0;
                let at = Rect::new(x + 2.0, end, button_width(p, "Try again"), TALL);
                if button(p, ui, at, "Try again", ButtonStyle::Soft, true) {
                    job = Some(Job::Fetch(source.clone()));
                }
                end + TALL
            }
            _ => note(p, (x, y, w), "Looking in the repository…"),
        };
        if dropped {
            job = Some(Job::RemoveRepository(source.clone()));
            self.back();
        }
        if let Some(job) = job {
            view.start(job, actions);
        }
        if let Some(source) = opened {
            self.open(source, view, actions);
        }
        end
    }

    /// What a repository offers: its skills by plugin, then the plugins it lists from elsewhere. Sets the job
    /// a click asked for, or the repository to open. Returns where it ends.
    fn offers(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, mut y, w): (f32, f32, f32),
        (source, catalog): (&Source, &Catalog),
        view: &SkillsView,
        (job, opened): (&mut Option<Job>, &mut Option<Source>),
    ) -> f32 {
        let t = p.theme;
        // A filter, once there is much to look through.
        let count = catalog.skills().count() + catalog.elsewhere.len();
        if count > FILTER_FROM {
            let field = Rect::new(x, y, w, 40.0);
            let inner = Rect::new(field.x + 26.0, field.y, field.w - 26.0, field.h);
            if ui.pressed {
                self.filtering = ui.hovered(field);
            }
            let layout = self.filter.layout(p, 0, inner.w);
            let edge = if self.filtering { t.border_focus } else { t.border };
            p.bordered(field, t.surface, theme::RADIUS_SM, 1.0, edge);
            icon::draw(p, icon::SEARCH, (field.x + 18.0, field.y + 20.0), 15.0, t.text_faint);
            self.filter.draw(0, p, ui, inner, layout, "Filter by name or description", true);
            y += 40.0 + 24.0;
        }
        let wanted = self.filter.text(0).trim().to_lowercase();
        let fits = |name: &str, description: &str| fits(&wanted, name, description);
        let mut shown_any = false;
        for (index, plugin) in catalog.groups.iter().enumerate() {
            let skills: Vec<&Skill> =
                plugin.skills.iter().filter(|skill| fits(&skill.name, &skill.description)).collect();
            if skills.is_empty() {
                continue;
            }
            shown_any = true;
            if !plugin.name.is_empty() {
                y = heading(p, ui, (x, y, w), &plugin.name, &plugin.description);
            }
            let mut group = Group::open(p, &format!("offers {index}"), (x, y, w));
            for skill in skills {
                *job = offered(p, ui, &mut group, skill, source, view).or(job.take());
            }
            y = group.close(p, ui) + UNDER;
        }
        let elsewhere: Vec<_> =
            catalog.elsewhere.iter().filter(|plugin| fits(&plugin.name, &plugin.description)).collect();
        if !elsewhere.is_empty() {
            shown_any = true;
            y = heading(p, ui, (x, y, w), "In other repositories", "Plugins this marketplace lists from elsewhere.");
            let mut group = Group::open(p, "elsewhere", (x, y, w));
            for plugin in elsewhere {
                if group.leads(p, ui, (&plugin.name, &plugin.description), "", None) {
                    *opened = Some(plugin.source.clone());
                }
            }
            y = group.close(p, ui) + UNDER;
        }
        if shown_any {
            return y - UNDER;
        }
        note(p, (x, y, w), if wanted.is_empty() { "No skills here." } else { "Nothing fits the filter." })
    }
}

/// A plugin's name over what it is for. Returns where the sheet with its skills begins.
fn heading(p: &mut Painter, ui: &mut Ui, (x, y, w): (f32, f32, f32), name: &str, description: &str) -> f32 {
    let (y, _) = caption(p, ui, (x, y, w), name, None);
    if description.is_empty() { y } else { note(p, (x, y - 6.0, w), description) + 12.0 }
}

/// An installed skill, as a row of `group`: what it is for, its update when its repository has one, and what
/// removes it. Returns the job a click asked for.
fn installed(p: &mut Painter, ui: &mut Ui, group: &mut Group, skill: &Skill, view: &SkillsView) -> Option<Job> {
    let standing = view.standing(&skill.name);
    let room = match standing {
        Some((Standing::Newer(_), _)) => 130.0,
        Some((Standing::Gone, _)) => 210.0,
        _ => 40.0,
    };
    let row = group.row(p, (&skill.name, &skill.description), room);
    if !seen(p, row) {
        return None;
    }
    if view.busy.contains(&skill.name) {
        says(p, row, 0.0, "Working…");
        return None;
    }
    let mut job = icon_at(p, ui, row, 0, icon::TRASH).1.then(|| Job::Remove(skill.name.clone()));
    match standing {
        Some((Standing::Newer(newer), source)) => {
            let at = at_right(row, button_width(p, "Update"), 30.0);
            if button(p, ui, at, "Update", ButtonStyle::Soft, true) {
                job = Some(Job::Install(Box::new(newer.clone()), source.clone()));
            }
        }
        // Its repository dropped it: said beside the bin, which is the user's to press.
        Some((Standing::Gone, _)) => {
            says(p, row, 32.0, GONE);
        }
        _ => {}
    }
    job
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

/// A skill a repository offers, as a row of `group` with what can be done with it at its right: Install, or what
/// stands in its way. Returns the job a click asked for.
fn offered(
    p: &mut Painter,
    ui: &mut Ui,
    group: &mut Group,
    skill: &Skill,
    source: &Source,
    view: &SkillsView,
) -> Option<Job> {
    let t = p.theme;
    let row = group.row(p, (&skill.name, &skill.description), 120.0);
    if !seen(p, row) {
        return None;
    }
    let (glyph, text) = match Offer::of(skill, source, view) {
        offer @ (Offer::Update | Offer::Install) => {
            let label = if offer == Offer::Update { "Update" } else { "Install" };
            let at = at_right(row, button_width(p, label), 0.0);
            return button(p, ui, at, label, ButtonStyle::Soft, true)
                .then(|| Job::Install(Box::new(skill.clone()), source.clone()));
        }
        Offer::Busy => (None, "Working…"),
        Offer::Installed => (Some(icon::CHECK), "Installed"),
        Offer::Taken => (None, "Name taken"),
    };
    let left = says(p, row, 0.0, text);
    if let Some(glyph) = glyph {
        icon::draw(p, glyph, (left - 13.0, row.y + row.h * 0.5), 14.0, t.text_muted);
    }
    None
}

/// Quiet words at the end of `row`, `before` from what else ends it. Returns where they begin.
fn says(p: &mut Painter, row: Rect, before: f32, text: &str) -> f32 {
    let ink = p.theme.text_muted;
    let words = p.layout(text, theme::ROW_NOTE, None);
    let left = row.right() - PAD - before - words.width();
    p.text(&words, left, row.y + (row.h - words.height()) * 0.5, ink);
    left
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
