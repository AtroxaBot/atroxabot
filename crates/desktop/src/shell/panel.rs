//! The side panel, right of the session: what the session used and how full
//! its context is, the agent's task list and the turn's subagents, where
//! the Claude account's plan limits stand, and its folder's git repository
//! (the branch, the pull request it is on and what changed: committing and
//! pushing are the agent's to do). A changed file opens as a diff, a modal.

#![expect(clippy::many_single_char_names, reason = "p, t, x, y and w are the drawing code's names everywhere")]

use std::time::{Duration, Instant};

use atroxabot_core::git::{Change, GitFile, GitStatus, Job, PullRequest, PullState, Report};
use atroxabot_core::skills::Loaded;
use atroxabot_core::stats::{Calls, Tally};
use atroxabot_core::{ConnectionKind, ContextPart, LimitWindow, Limits, Todo, TodoState};
use winit::window::CursorIcon;

use super::change::Touched;
use super::menu::Menu;
use super::plan;
use super::thread::{Thread, agent_mark};
use super::widgets::{Scroll, dropdown_frame, field_label, modal};
use super::{Modal, Shell, ago, compact, money, ran_on, until};
use crate::app::Action;
use crate::paint::{Color, Painter, Rect, fade, mix};
use crate::text::Style;
use crate::theme::{self, Palette};
use crate::tip::{Figure, Mark, Row, Tip};
use crate::ui::{Ui, icon, icon_button, id};

/// The panel's width.
pub(super) const WIDTH: f32 = 320.0;
/// Height of a changed file's row.
const FILE_H: f32 = 30.0;
/// How long GitHub is not asked again about the branch's pull request
/// when the repository is read again by itself (the window coming back,
/// a turn ending); the refresh button and another branch always ask.
const PULL_AGAIN: Duration = Duration::from_secs(20);
/// Height of a line of a diff.
const LINE_H: f32 = 19.0;
/// What a tab in a diff's line is drawn as.
const TAB: &str = "    ";
/// Most tasks of the agent's list shown at once.
const TASKS_SHOWN: usize = 8;
/// A control in `at` that stops a task: a small square, as the message
/// box's own stop shows. Returns whether it was clicked.
fn stop_control(p: &mut Painter, ui: &mut Ui, at: Rect, key: u64) -> bool {
    let t = p.theme;
    let hovered = ui.hovered(at);
    let hover = ui.anim(id(("stop-hover", key)), f32::from(u8::from(hovered)));
    p.rect(at, fade(t.active, hover), theme::RADIUS_SM);
    let (cx, cy) = (at.x + at.w * 0.5, at.y + at.h * 0.5);
    p.rect(Rect::new(cx - 4.0, cy - 4.0, 8.0, 8.0), mix(t.text_muted, t.text, hover), 2.0);
    ui.tip(key, at, || Tip::text("Stop".to_owned()));
    if hovered {
        ui.cursor = CursorIcon::Pointer;
    }
    hovered && ui.clicked(at)
}

/// Most subagents of a turn listed at once.
const AGENTS_SHOWN: usize = 8;
/// How old an account's plan limits may be, in seconds, before the panel says so.
const FRESH: u64 = 10 * 60;
/// The diff's text.
const MONO: Style = Style::mono(12.5);
/// From how full a context on, its place in the provider's prompt cache is worth a line: a smaller one
/// costs little to read anew.
const CACHE_MATTERS: u64 = 100_000;

/// How strongly the parts of a figure are drawn, the largest first: what follows the last is as faint.
const SHADES: [f32; 6] = [1.0, 0.66, 0.47, 0.34, 0.25, 0.18];
/// Cells in the grid a context is drawn as: each a hundredth of it.
const CELLS: usize = 100;
/// Most tools a card names before the rest count as one.
const TOOLS_NAMED: usize = 6;
/// Most skills a card names.
const SKILLS_NAMED: usize = 8;
/// Longest line a card says of a skill, in characters.
const SKILL_LINE: usize = 120;

/// What the panel says, under a context of `context` tokens, of its place in the provider's prompt cache,
/// kept until `until` (Unix seconds, 0 when not known), and whether that is over at `now`. `None` when
/// there is nothing worth saying.
fn cache_note(context: u64, until: u64, now: u64) -> Option<(String, bool)> {
    if until == 0 || context < CACHE_MATTERS {
        return None;
    }
    if until <= now {
        return Some(("No longer cached".to_owned(), true));
    }
    Some((format!("Cached for {} more min", (until - now).div_ceil(60)), false))
}

/// What resting the mouse on that line explains.
fn cache_tip(context: u64, over: bool) -> Tip {
    let size = compact(context);
    Tip::text(if over {
        format!(
            "The provider no longer keeps this conversation cached: the next message counts all {size} tokens \
             in full, once. Compacting first costs about the same and leaves a small context for what follows."
        )
    } else {
        format!(
            "Until then a message reads this conversation from the provider's cache, at about a tenth of the \
             usage. Later, all {size} tokens count in full, once. Compacting before that is cheap."
        )
    })
}

/// Words that act, ending at `right`: brighter under the mouse. Returns whether they were clicked.
fn link(p: &mut Painter, ui: &mut Ui, words: &str, (right, y): (f32, f32)) -> bool {
    let t = p.theme;
    let text = p.layout(words, theme::TINY, None);
    let rect = Rect::new(right - text.width() - 6.0, y - 3.0, text.width() + 12.0, text.height() + 6.0);
    let hovered = ui.hovered(rect);
    let hover = ui.anim(id(("link", words)), f32::from(u8::from(hovered)));
    p.rect(rect, fade(t.hover, hover), theme::RADIUS_SM);
    p.text(&text, right - text.width(), y, mix(t.text_muted, t.text, hover));
    if hovered {
        ui.cursor = CursorIcon::Pointer;
    }
    hovered && ui.clicked(rect)
}

/// A line of what the session used: its name, and what it comes to at the right. It is washed
/// under the mouse, as what opens into more is. Returns where it is, `height` tall, for its tooltip.
fn usage_row(
    p: &mut Painter,
    ui: &mut Ui,
    (x, y, w): (f32, f32, f32),
    (name, value): (&str, &str),
    height: f32,
) -> Rect {
    let t = p.theme;
    let row = Rect::new(x - 8.0, y - 3.0, w + 16.0, height);
    let hover = ui.anim(id(("usage", name)), f32::from(u8::from(ui.hovered(row))));
    p.rect(row, fade(t.hover, hover), theme::RADIUS_SM);
    p.label(name, theme::SMALL, x, y, mix(t.text_muted, t.text, hover));
    let value = p.layout(value, theme::SMALL, None);
    p.text(&value, x + w - value.width(), y, t.text);
    row
}

/// How strongly each of `sizes` is drawn in a figure: the largest the strongest ([`SHADES`]).
fn shades(sizes: &[u64]) -> Vec<f32> {
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by_key(|at| std::cmp::Reverse(sizes[*at]));
    let mut shades = vec![0.0; sizes.len()];
    for (rank, at) in order.into_iter().enumerate() {
        shades[at] = SHADES[rank.min(SHADES.len() - 1)];
    }
    shades
}

/// "12%" of `whole`: "<1%" for what is there but rounds to none.
fn share(part: u64, whole: u64) -> String {
    let percent = part as f64 / whole.max(1) as f64 * 100.0;
    if part > 0 && percent < 0.5 { "<1%".to_owned() } else { format!("{percent:.0}%") }
}

/// The cells of a grid of [`CELLS`] that stands for `whole` tokens: those of each of `held` (its
/// tokens and its mark) in order, then what is free, then the `reserved` ones at its end. What
/// holds anything shows as a cell at least, at the cost of the largest.
fn cells(held: &[(u64, Mark)], reserved: u64, whole: u64) -> Vec<Mark> {
    let of = |tokens: u64| -> usize {
        let cells = (tokens as f64 / whole.max(1) as f64 * CELLS as f64).round() as usize;
        if tokens > 0 { cells.clamp(1, CELLS) } else { 0 }
    };
    let mut counts: Vec<usize> = held.iter().map(|(tokens, _)| of(*tokens)).collect();
    let kept = of(reserved);
    while counts.iter().sum::<usize>() + kept > CELLS {
        let Some(most) = counts.iter_mut().max_by_key(|count| **count).filter(|count| **count > 1) else { break };
        *most -= 1;
    }
    let mut grid: Vec<Mark> = Vec::with_capacity(CELLS);
    for ((_, mark), count) in held.iter().zip(counts) {
        grid.extend(std::iter::repeat_n(*mark, count));
    }
    grid.truncate(CELLS - kept.min(CELLS));
    grid.resize(CELLS - kept.min(CELLS), Mark::Free);
    grid.resize(CELLS, Mark::Reserved);
    grid
}

/// The repository of the folder the open session works in.
#[derive(Default)]
pub(super) struct GitView {
    /// The folder `status` is of.
    pub folder: String,
    /// `None` when the folder is in no repository (or was not read yet).
    pub status: Option<GitStatus>,
    /// The status is being read.
    loading: bool,
    /// The pull request of the branch GitHub was last asked about.
    pub pull: Option<PullRequest>,
    /// The branch the last question was about: another one checked out asks again.
    pub pull_branch: String,
    /// The folder a question to GitHub is out for.
    pulling: Option<String>,
    /// When GitHub was last asked.
    pulled_at: Option<Instant>,
}

/// A changed file's diff, open as a modal.
pub(super) struct DiffView {
    file: GitFile,
    /// `None` while git is asked.
    text: Option<Result<String, String>>,
    /// The text is the app's own (what a turn did to the file, see
    /// `change.rs`), not git's: every line of it is a line of the file's,
    /// and nothing git answers replaces it.
    own: bool,
    scroll: Scroll,
    /// How far its long lines are scrolled sideways.
    across: Scroll,
}

/// What a window of a plan's limits is called: by the model it counts, when
/// the provider named it (a week of a model's own), else by its own name.
/// Claude Code's own `/usage` calls `seven_day_overage_included` the week's
/// limit for Fable.
fn window_name(window: &LimitWindow) -> String {
    let name = window.name.as_str();
    if !window.label.is_empty() {
        return if name.starts_with("seven_day") { format!("Weekly, {}", window.label) } else { window.label.clone() };
    }
    match name {
        "five_hour" => "5-hour limit".to_owned(),
        "seven_day" => "Weekly limit".to_owned(),
        "seven_day_overage_included" => "Weekly, Fable".to_owned(),
        other => match other.strip_prefix("seven_day_") {
            // A model's own week: its name, capitalised.
            Some(model) => {
                let model = model.replace('_', " ");
                let mut letters = model.chars();
                let first: String = letters.next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
                format!("Weekly, {first}{}", letters.as_str())
            }
            None => other.replace('_', " "),
        },
    }
}

/// How old plan limits last reported at `at` are at `now`, once they are
/// no longer fresh: news of an account only comes with its replies in this
/// app, so numbers that have stood a while say since when.
fn limits_age(at: u64, now: u64) -> Option<String> {
    if at == 0 {
        return Some("Kept from an earlier run".to_owned());
    }
    (now.saturating_sub(at) >= FRESH).then(|| format!("Reported {} ago", ago(now, at)))
}

/// A plan's limits as bars, one per window, each with how much is used
/// and when it starts over. A window that started over since it was last
/// reported is shown empty. Returns where they end.
pub(super) fn limit_bars(p: &mut Painter, limits: &Limits, (x, mut y, w): (f32, f32, f32)) -> f32 {
    let t = p.theme;
    let now = atroxabot_core::unix_now();
    for window in &limits.windows {
        let over = window.resets > 0 && window.resets <= now;
        let full = if over { 0.0 } else { window.used.clamp(0.0, 1.0) as f32 };
        p.label(&window_name(window), theme::SMALL, x, y, t.text_muted);
        let used = p.layout(&format!("{:.0}%", full * 100.0), theme::SMALL, None);
        p.text(&used, x + w - used.width(), y, t.text);
        y += 24.0;
        p.rect(Rect::new(x, y, w, 4.0), t.hover, 2.0);
        if full > 0.0 {
            let ink = mix(t.text_muted, t.danger, ((full - 0.7) / 0.3).max(0.0));
            p.rect(Rect::new(x, y, (w * full).max(4.0), 4.0), ink, 2.0);
        }
        y += 10.0;
        if window.resets > 0 {
            let when = if over {
                "Started over since".to_owned()
            } else if full >= 1.0 {
                format!("Limit reached · starts over {}", until(now, window.resets))
            } else {
                format!("Starts over {}", until(now, window.resets))
            };
            p.label(&when, theme::TINY, x, y, if full >= 1.0 { t.danger } else { t.text_faint });
            y += 18.0;
        } else if full >= 1.0 {
            p.label("Limit reached", theme::TINY, x, y, t.danger);
            y += 18.0;
        }
        y += 8.0;
    }
    y
}

/// The colour a kind of change is written in.
fn change_ink(t: &Palette, change: Change) -> Color {
    match change {
        Change::Added => t.positive,
        Change::Deleted | Change::Conflict => t.danger,
        Change::Modified | Change::Renamed => t.text_muted,
    }
}

/// "+12" and "−3" ending at `right`, in the diff's colours. Returns where they start.
pub(super) fn counts(p: &mut Painter, (added, removed): (u32, u32), right: f32, y: f32) -> f32 {
    let t = p.theme;
    let mut x = right;
    for (count, sign, ink) in [(removed, '−', t.danger), (added, '+', t.positive)] {
        if count > 0 {
            let text = p.layout(&format!("{sign}{count}"), theme::TINY, None);
            x -= text.width();
            p.text(&text, x, y, ink);
            x -= 6.0;
        }
    }
    x
}

impl DiffView {
    /// The diff of `file`, still to be read.
    pub fn new(file: GitFile) -> Self {
        Self { file, text: None, own: false, scroll: Scroll::default(), across: Scroll::default() }
    }

    /// What a turn did to a file, as its own edits say.
    pub fn of_turn(file: &Touched) -> Self {
        let named =
            GitFile { path: file.path.clone(), change: Change::Modified, added: file.added, removed: file.removed };
        Self { text: Some(Ok(file.text())), own: true, ..Self::new(named) }
    }

    /// Draws the diff over `view`. Returns whether it was closed.
    pub fn draw(&mut self, p: &mut Painter, ui: &mut Ui, view: Rect) -> bool {
        let t = p.theme;
        let (card, outside) = modal(p, ui, view, (1000.0, 800.0), "diff");
        let mut close = outside;
        if icon_button(p, ui, Rect::new(card.right() - 44.0, card.y + 14.0, 30.0, 30.0), icon::X, true) {
            close = true;
        }
        let letter = p.label(
            self.file.change.letter(),
            theme::HEADING,
            card.x + 24.0,
            card.y + 19.0,
            change_ink(&t, self.file.change),
        );
        let left = counts(p, (self.file.added, self.file.removed), card.right() - 58.0, card.y + 23.0);
        let mut path = p.layout(&self.file.path, theme::HEADING, None);
        path.truncate(p.fonts, left - card.x - 50.0 - letter);
        p.text(&path, card.x + 34.0 + letter, card.y + 19.0, t.text);
        p.rect(Rect::new(card.x + 1.0, card.y + 56.0, card.w - 2.0, 1.0), t.border, 0.0);
        let body = Rect::new(card.x + 1.0, card.y + 57.0, card.w - 2.0, card.h - 66.0);
        let note = match &self.text {
            None => Some("Reading the diff…".to_owned()),
            Some(Err(why)) => Some(why.clone()),
            Some(Ok(text)) if text.trim().is_empty() => {
                Some("Nothing to show: a binary file, or only its mode changed.".to_owned())
            }
            Some(Ok(_)) => None,
        };
        let (Some(Ok(text)), None) = (&self.text, &note) else {
            let note = p.layout(note.as_deref().unwrap_or_default(), theme::SMALL, Some(body.w - 48.0));
            p.text(&note, body.x + 24.0, body.y + 20.0, t.text_faint);
            return close;
        };
        let hovered = body.contains(ui.mouse);
        let offset = self.scroll.update(ui, hovered);
        // Sideways it scrolls the same way, fed the sideways wheel (Shift turns a plain one).
        std::mem::swap(&mut ui.scroll, &mut ui.scroll_x);
        let across = self.across.update(ui, hovered);
        std::mem::swap(&mut ui.scroll, &mut ui.scroll_x);
        // ponytail: columns are counted in characters of one width, so a long line of wide glyphs (CJK,
        // emoji) drifts when scrolled sideways. Lay the whole line out if that matters.
        let column = p.layout("0", MONO, None).width().max(1.0);
        let (skipped, columns) = ((across / column) as usize, (body.w / column) as usize + 2);
        let clip = p.push_clip(body);
        let first = (offset / LINE_H) as usize;
        let visible = (body.h / LINE_H) as usize + 2;
        // The lines that name a file come before its first part ("@@"): within a part a line is what its
        // first character says, so a removed "-- note" is no "---" header.
        let mut part = self.own;
        // Only the lines in view are laid out.
        for (index, line) in text.lines().enumerate().take(first + visible) {
            if line.starts_with("diff ") {
                part = false;
            }
            let names = !part && ["+++", "---", "diff ", "index "].iter().any(|start| line.starts_with(start));
            part |= line.starts_with("@@");
            if index < first {
                continue;
            }
            let y = body.y + 8.0 + index as f32 * LINE_H - offset;
            let (ink, wash) = if names {
                (t.text_faint, None)
            } else if line.starts_with('+') {
                (t.positive, Some(fade(t.positive, 0.1)))
            } else if line.starts_with('-') {
                (t.danger, Some(fade(t.danger, 0.1)))
            } else if line.starts_with("@@") {
                (t.text_faint, Some(t.code_bg))
            } else {
                (t.text_muted, None)
            };
            if let Some(wash) = wash {
                p.rect(Rect::new(body.x, y, body.w, LINE_H), wash, 0.0);
            }
            // Only the part of the line in view is laid out.
            let shown: String = line.replace('\t', TAB).chars().skip(skipped).take(columns).collect();
            p.label(&shown, MONO, body.x + 20.0 + skipped as f32 * column - across, y + 1.0, ink);
        }
        p.set_clip(clip);
        let content = text.lines().count() as f32 * LINE_H + 16.0;
        self.scroll.finish(ui, content, body.h);
        self.scroll.bar(p, ui, body, content);
        let widest = text.lines().map(|line| line.chars().count() + (TAB.len() - 1) * line.matches('\t').count()).max();
        let wide = widest.unwrap_or(0) as f32 * column + 40.0;
        self.across.finish(ui, wide, body.w);
        self.across.bar_across(p, ui, body, wide);
        close
    }
}

impl Shell {
    /// The folder the open session works in, or the next one will: the
    /// user's home when none was chosen.
    pub(super) fn work_folder(&self) -> String {
        let folder = self.folder_in_use();
        if folder.trim().is_empty() {
            std::env::home_dir().map(|home| home.display().to_string()).unwrap_or_default()
        } else {
            folder
        }
    }

    /// Asks git to do `job` in the session's folder.
    fn git_job(&mut self, job: Job, actions: &mut Vec<Action>) {
        let folder = self.work_folder();
        if folder != self.git.folder {
            // Another repository: what GitHub said was of the last one.
            (self.git.pull, self.git.pulled_at) = (None, None);
            self.git.pull_branch.clear();
        }
        self.git.folder = folder;
        self.git.loading = true;
        actions.push(Action::Git { folder: self.git.folder.clone(), job });
    }

    /// Reads the repository again, if the panel is there to show it.
    pub(super) fn refresh_git(&mut self, actions: &mut Vec<Action>) {
        if self.config.panel {
            // Of another folder, the pull request is asked about once its status is in.
            let moved = self.work_folder() != self.git.folder;
            self.git_job(Job::Refresh, actions);
            if !moved {
                self.ask_pull(false, actions);
            }
        }
    }

    /// Asks GitHub which pull request the branch is on, unless a question is
    /// out already or, short of `now`, one was asked a moment ago.
    fn ask_pull(&mut self, now: bool, actions: &mut Vec<Action>) {
        let recent = self.git.pulled_at.is_some_and(|at| at.elapsed() < PULL_AGAIN);
        if self.git.pulling.as_deref() == Some(self.git.folder.as_str()) || (recent && !now) {
            return;
        }
        self.git.pull_branch = self.git.status.as_ref().map(|status| status.branch.clone()).unwrap_or_default();
        (self.git.pulling, self.git.pulled_at) = (Some(self.git.folder.clone()), Some(Instant::now()));
        actions.push(Action::Git { folder: self.git.folder.clone(), job: Job::Pull });
    }

    /// Git answered about `folder`.
    pub fn git_report(&mut self, folder: &str, report: Report) {
        if let Report::Pull { .. } = report
            && self.git.pulling.as_deref() == Some(folder)
        {
            self.git.pulling = None;
        }
        if folder != self.git.folder {
            return;
        }
        match report {
            Report::Pull { pull, .. } => self.git.pull = pull,
            Report::Status { status, problem } => {
                (self.git.status, self.git.loading) = (status, false);
                if let Some(problem) = problem {
                    self.notify(problem);
                }
            }
            Report::Diff { path, text } => {
                if let Some(Modal::Diff(view)) = &mut self.modal
                    && view.file.path == path
                    && !view.own
                {
                    view.text = Some(text);
                }
            }
        }
    }

    /// Shows or hides the panel.
    pub(super) fn toggle_panel(&mut self, actions: &mut Vec<Action>) {
        self.config.panel = !self.config.panel;
        actions.push(Action::SaveConfig);
        self.refresh_git(actions);
    }

    /// Checks out `branch` in the session's folder.
    pub(super) fn switch_branch(&mut self, branch: &str, actions: &mut Vec<Action>) {
        if self.thread().is_some_and(|thread| thread.busy) {
            self.notify("Wait for the reply to finish, or stop it, before switching branch.".into());
        } else if self.git.status.as_ref().is_some_and(|status| status.branch != branch) {
            self.git_job(Job::Switch(branch.to_owned()), actions);
        }
    }

    /// When the open session's line about the provider's cache changes
    /// next (it runs out), in Unix seconds, while the panel shows one: the
    /// app wakes for it.
    pub(super) fn cache_turns(&self) -> Option<u64> {
        let thread = self.thread().filter(|thread| self.config.panel && !thread.busy)?;
        let (until, now) = (thread.session.cached_until, atroxabot_core::unix_now());
        cache_note(thread.session.context_tokens(), until, now).filter(|(_, over)| !over).map(|_| until)
    }

    /// What the open session used, as rows of a name and a number. Resting
    /// the mouse on one opens what it is made of beside the panel: what the
    /// context holds, where the tokens went, which tools were called, which
    /// skills are loaded, what each model cost. Under a large context a
    /// line says how long the provider keeps it cached, with *Compact*
    /// beside it. Returns where they end, and whether that was clicked.
    fn draw_usage(&self, p: &mut Painter, ui: &mut Ui, (x, mut y, w): (f32, f32, f32)) -> (f32, bool) {
        let t = p.theme;
        let Some(thread) = self.thread().filter(|thread| thread.session.tokens() > 0) else {
            p.label("Nothing used yet", theme::SMALL, x, y, t.text_faint);
            return (y + 26.0, false);
        };
        let mut compacting = false;
        let total = thread.total();
        let context = thread.session.context_tokens();
        // How much the model takes: what its engine said, or what its provider lists.
        let listed = || {
            let agent = self.agent_in_use()?;
            let connection = self.connection(&agent)?;
            self.model_info(&connection.id, &agent.model).map(|model| model.context_window)
        };
        let window = if thread.session.window > 0 { thread.session.window } else { listed().unwrap_or(0) };
        let filled = if window > 0 { format!("{} of {}", compact(context), compact(window)) } else { compact(context) };

        let row = usage_row(p, ui, (x, y, w), ("Context", &filled), if window > 0 { 38.0 } else { 24.0 });
        ui.tip(id("context"), row, || context_tip(&thread.session.context, window));
        y += 24.0;
        if window > 0 {
            let full = (context as f32 / window as f32).clamp(0.0, 1.0);
            p.rect(Rect::new(x, y, w, 4.0), t.hover, 2.0);
            p.rect(
                Rect::new(x, y, (w * full).max(4.0), 4.0),
                mix(t.text_muted, t.danger, ((full - 0.7) / 0.3).max(0.0)),
                2.0,
            );
            y += 14.0;
        }
        // While it works, every request keeps the cache: there is nothing to say.
        let note = cache_note(context, thread.session.cached_until, atroxabot_core::unix_now());
        if let Some((note, over)) = note.filter(|_| !thread.busy) {
            p.label(&note, theme::TINY, x, y - 2.0, t.text_faint);
            ui.tip(id("cache"), Rect::new(x - 8.0, y - 6.0, w + 16.0, 22.0), || cache_tip(context, over));
            compacting = link(p, ui, "Compact", (x + w, y - 2.0));
            y += 22.0;
        }

        let tokens = format!("{} in · {} out", compact(total.input), compact(total.output));
        for said in [("Tokens", tokens), ("From cache", format!("{:.0}%", total.cache_rate() * 100.0))] {
            let row = usage_row(p, ui, (x, y, w), (said.0, &said.1), 24.0);
            ui.tip(id(said.0), row, || tokens_tip(&total));
            y += 24.0;
        }
        let row = usage_row(p, ui, (x, y, w), ("Tool calls", &total.tools.to_string()), 24.0);
        ui.tip(id("tool-calls"), row, || tools_tip(&thread.spread().calls));
        y += 24.0;

        // The skills the conversation holds: the newest by name, and how many more.
        let skills = thread.skills();
        let on_hand = self.skills_on_hand(&thread.session);
        if !skills.is_empty() || on_hand > 0 {
            // One that was just loaded lights its row up for a moment.
            let count = skills.len() as f32;
            let fresh = (count - ui.drift(id(("skills-loaded", &thread.session.id)), count)).clamp(0.0, 1.0);
            let row = Rect::new(x - 8.0, y - 3.0, w + 16.0, 24.0);
            p.rect(row, fade(t.active, fresh), theme::RADIUS_SM);
            let row = usage_row(p, ui, (x, y, w), ("Skills", ""), 24.0);
            match skills.first() {
                None => {
                    let empty = p.layout("None loaded", theme::SMALL, None);
                    p.text(&empty, x + w - empty.width(), y, t.text_faint);
                }
                Some(newest) => {
                    let more = if skills.len() > 1 { format!("+{}", skills.len() - 1) } else { String::new() };
                    let more = p.layout(&more, theme::SMALL, None);
                    let gap = if skills.len() > 1 { 7.0 } else { 0.0 };
                    let mut name = p.layout(&newest.name, theme::SMALL, None);
                    name.truncate(p.fonts, w - 64.0 - more.width() - gap);
                    p.text(&more, x + w - more.width(), y, t.text_faint);
                    p.text(&name, x + w - more.width() - gap - name.width(), y, t.text);
                }
            }
            ui.tip(id("skills"), row, || skills_tip(&skills, on_hand, |name| self.skill_line(thread, name)));
            y += 24.0;
        }
        if total.cost > 0.0 {
            let row = usage_row(p, ui, (x, y, w), ("Cost", &money(total.cost)), 24.0);
            ui.tip(id("cost"), row, || cost_tip(&thread.spread().models, total.cost));
            y += 24.0;
        }
        (y, compacting)
    }

    /// How many skills the agent of `session` has to load from: those its engine lists to the
    /// model, where it named them, or else the library's when it lists any.
    fn skills_on_hand(&self, session: &atroxabot_core::Session) -> usize {
        let named = atroxabot_core::skills::listed(session).count();
        let lists = session.context.iter().any(|part| part.name == ContextPart::SKILLS);
        if named == 0 && lists { self.skills.installed.len() } else { named }
    }

    /// What the skill `name` is for, in a line: as the session's process says it, or the account,
    /// or the library.
    fn skill_line(&self, thread: &Thread, name: &str) -> Option<String> {
        let is = |known: &str| atroxabot_core::skills::same_name(known, name);
        let said = thread.commands.as_ref().and_then(|commands| commands.iter().find(|(known, _)| is(known)));
        let line = if let Some((_, line)) = said {
            line.clone()
        } else {
            let skill = self.skills.installed.iter().find(|skill| is(&skill.name))?;
            skill.description.lines().next().unwrap_or_default().to_owned()
        };
        let line = line.trim();
        (!line.is_empty()).then(|| {
            if line.chars().count() > SKILL_LINE {
                format!("{}…", line.chars().take(SKILL_LINE).collect::<String>().trim_end())
            } else {
                line.to_owned()
            }
        })
    }

    /// The agent's task list, when it keeps one: what is done, what it is
    /// doing now and what is still to do. With more than fit, the ones
    /// around the task in hand are shown. Returns where it ends (`y` itself
    /// when there is no list).
    /// Resting the mouse on a task cut short shows it in full, with what the agent wrote of it.
    fn draw_todos(&self, p: &mut Painter, ui: &mut Ui, (x, mut y, w): (f32, f32, f32)) -> f32 {
        let t = p.theme;
        let todos = self.thread().map(Thread::todos);
        let todos = todos.as_ref().map_or(&[][..], |todos| todos.as_slice());
        if todos.is_empty() {
            return y;
        }
        p.rect(Rect::new(x - 16.0, y, w + 32.0, 1.0), t.border, 0.0);
        y += 18.0;
        field_label(p, icon::LIST, "TASKS", x, y);
        let done = todos.iter().filter(|todo| todo.state == TodoState::Done).count();
        let count = p.layout(&format!("{done} of {}", todos.len()), theme::TINY, None);
        p.text(&count, x + w - count.width(), y + 1.0, t.text_faint);
        y += 26.0;
        let current = todos.iter().position(|todo| todo.state != TodoState::Done).unwrap_or(0);
        let first = current.saturating_sub(2).min(todos.len().saturating_sub(TASKS_SHOWN));
        for todo in todos.iter().skip(first).take(TASKS_SHOWN) {
            let mark = Rect::new(x + 2.0, y + 4.0, 10.0, 10.0);
            let ink = match todo.state {
                TodoState::Done => {
                    icon::draw(p, icon::CHECK, (x + 7.0, y + 9.0), 13.0, t.text_faint);
                    t.text_faint
                }
                TodoState::Active => {
                    p.rect(mark, t.text, 5.0);
                    t.text
                }
                TodoState::Pending => {
                    p.bordered(mark, fade(t.text, 0.0), 5.0, 1.0, t.text_faint);
                    t.text_muted
                }
            };
            let mut subject = p.layout(&todo.subject, theme::SMALL, None);
            // Only a task cut short, or with more to it, has anything to add.
            let more = subject.width() > w - 22.0 || !todo.detail.trim().is_empty();
            subject.truncate(p.fonts, w - 22.0);
            p.text(&subject, x + 22.0, y, ink);
            if more {
                ui.tip(id(("task", &todo.id)), Rect::new(x - 8.0, y - 4.0, w + 16.0, 24.0), || todo_tip(todo));
            }
            y += 24.0;
        }
        let hidden = todos.len().saturating_sub(first + TASKS_SHOWN);
        if hidden + first > 0 {
            p.label(&format!("{} more", hidden + first), theme::TINY, x + 22.0, y, t.text_faint);
            y += 20.0;
        }
        y + 6.0
    }

    /// The subagents of the turn, when it has any: how each is doing and
    /// what it is for. A click opens one in the conversation's place, a
    /// click on the open one goes back. With more than fit, the ones from
    /// the first still at work are shown. Returns where the list ends (`y`
    /// itself when there are none).
    fn draw_subagents(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, mut y, w): (f32, f32, f32),
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        let agents = self.thread().map(Thread::subagents).unwrap_or_default();
        let stops = self.stops_tasks();
        if agents.is_empty() {
            return y;
        }
        p.rect(Rect::new(x - 16.0, y, w + 32.0, 1.0), t.border, 0.0);
        y += 18.0;
        field_label(p, icon::BOT, "SUBAGENTS", x, y);
        let done = agents.iter().filter(|agent| !agent.running).count();
        let count = p.layout(&format!("{done} of {}", agents.len()), theme::TINY, None);
        p.text(&count, x + w - count.width(), y + 1.0, t.text_faint);
        y += 26.0;
        let working = agents.iter().position(|agent| agent.running).unwrap_or(agents.len());
        let first = working.min(agents.len().saturating_sub(AGENTS_SHOWN));
        let mut pick = None;
        for agent in agents.iter().skip(first).take(AGENTS_SHOWN) {
            let row = Rect::new(x - 8.0, y - 4.0, w + 16.0, 26.0);
            let hovered = ui.hovered(row);
            let hover = ui.anim(id(("subagent", &agent.id)), f32::from(u8::from(hovered || agent.open)));
            p.rect(row, fade(t.hover, hover), theme::RADIUS_SM);
            let ink = mix(if agent.running { t.text } else { t.text_muted }, t.text, hover);
            agent_mark(p, ui, (x + 7.0, y + 9.0), (agent.running, agent.failed), ink);
            // One at work can be stopped on its own: the control shows on its row under the mouse.
            let stop =
                (stops && agent.running && hovered).then(|| Rect::new(row.right() - 26.0, row.y + 2.0, 22.0, 22.0));
            let mut label = p.layout(&agent.label, theme::SMALL, None);
            label.truncate(p.fonts, w - if stop.is_some() { 48.0 } else { 22.0 });
            p.text(&label, x + 22.0, y, ink);
            let stopping = stop.is_some_and(|stop| stop_control(p, ui, stop, id(("stop-subagent", &agent.id))));
            if stopping {
                self.stop_task(&agent.id, actions);
            } else if hovered && !stop.is_some_and(|stop| ui.hovered(stop)) {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(row) {
                    pick = Some((!agent.open).then(|| agent.id.clone()));
                }
            }
            y += 26.0;
        }
        let hidden = agents.len().saturating_sub(AGENTS_SHOWN);
        if hidden > 0 {
            p.label(&format!("{hidden} more"), theme::TINY, x + 22.0, y, t.text_faint);
            y += 20.0;
        }
        if let Some(pick) = pick
            && let Some(thread) = self.thread_mut()
        {
            // It shows with the next frame.
            thread.open_agent(pick);
            ui.animating = true;
        }
        y + 6.0
    }

    /// What the session's Claude Code runs in the background (a command, a
    /// monitor), while it does: what each was started for. It is drawn
    /// still, as a running command may take an hour. Returns where the
    /// list ends (`y` itself when nothing runs).
    fn draw_background(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, mut y, w): (f32, f32, f32),
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        let Some(tasks) = self.thread().map(|thread| thread.background.clone()).filter(|tasks| !tasks.is_empty())
        else {
            return y;
        };
        let stops = self.stops_tasks() || self.stops_commands();
        p.rect(Rect::new(x - 16.0, y, w + 32.0, 1.0), t.border, 0.0);
        y += 18.0;
        field_label(p, icon::TERMINAL, "IN THE BACKGROUND", x, y);
        let count = p.layout(&tasks.len().to_string(), theme::TINY, None);
        p.text(&count, x + w - count.width(), y + 1.0, t.text_faint);
        y += 26.0;
        for task in tasks.iter().take(AGENTS_SHOWN) {
            let row = Rect::new(x - 8.0, y - 4.0, w + 16.0, 24.0);
            p.rect(Rect::new(x + 4.0, y + 6.0, 6.0, 6.0), t.text_muted, 3.0);
            let stop = (stops && ui.hovered(row)).then(|| Rect::new(row.right() - 26.0, row.y + 1.0, 22.0, 22.0));
            let room = w - if stop.is_some() { 48.0 } else { 22.0 };
            let what = if task.what.is_empty() { "A command" } else { task.what.as_str() };
            let mut label = p.layout(what, theme::SMALL, None);
            let cut = label.width() > room;
            label.truncate(p.fonts, room);
            p.text(&label, x + 22.0, y, t.text);
            if stop.is_some_and(|stop| stop_control(p, ui, stop, id(("stop-background", &task.id)))) {
                self.stop_task(&task.id, actions);
            } else if cut && !stop.is_some_and(|stop| ui.hovered(stop)) {
                ui.tip(id(("background", &task.id)), row, || Tip::text(what.to_owned()));
            }
            y += 24.0;
        }
        let hidden = tasks.len().saturating_sub(AGENTS_SHOWN);
        if hidden > 0 {
            p.label(&format!("{hidden} more"), theme::TINY, x + 22.0, y, t.text_faint);
            y += 20.0;
        }
        y + 6.0
    }

    /// Whether the open session's tasks can be stopped one at a time: its
    /// Claude Code runs, which stops a subagent or a command on its own.
    fn stops_tasks(&self) -> bool {
        let Some(thread) = self.thread().filter(|thread| thread.live) else { return false };
        let provider = ran_on(thread, &self.agents);
        self.config.connection(&provider).is_some_and(|connection| connection.kind == ConnectionKind::ClaudeAgent)
    }

    /// Whether the commands the open session's Antigravity or Grok left running can be stopped: between
    /// turns its stop ends them, all of them at once. While a turn runs it would end the turn.
    fn stops_commands(&self) -> bool {
        let Some(thread) = self.thread().filter(|thread| thread.live && !thread.busy) else { return false };
        let provider = ran_on(thread, &self.agents);
        self.config.connection(&provider).is_some_and(|connection| connection.kind.is_acp())
    }

    /// Stops the task the call `call` of the open session started.
    fn stop_task(&self, call: &str, actions: &mut Vec<Action>) {
        if let Some(thread) = self.thread() {
            actions.push(Action::StopTask { session: thread.session.id.clone(), call: call.to_owned() });
        }
    }

    /// The account whose plan limits the panel shows: the one the top bar
    /// names, which the open session thinks through and its next message
    /// goes to (whatever account it ran on before). `None` when that is an
    /// API provider.
    pub(super) fn limits_account(&self) -> Option<String> {
        let connection = self.agent_in_use().and_then(|agent| self.connection(&agent))?;
        connection.kind.is_account().then_some(connection.id)
    }

    /// Where the plan limits of the account the top bar names stand: a bar
    /// per window and when it starts over (and since when they stand, once
    /// that is a while), or a line saying when they are known. They are
    /// asked about by themselves now and then while the window has the
    /// user's attention, and at once with the refresh icon by them
    /// (`plan.rs`); a line under them says when Claude Code's answer is no
    /// longer understood. Who is signed in to the account is not put on
    /// screen here. Returns where they end (`y` itself for an API provider).
    fn draw_limits(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, mut y, w): (f32, f32, f32),
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        let Some(account) = self.limits_account() else { return y };
        if ui.focused {
            self.check_limits(&account, plan::RECHECK, false, actions);
        }
        p.rect(Rect::new(x - 16.0, y, w + 32.0, 1.0), t.border, 0.0);
        y += 18.0;
        field_label(p, icon::ACTIVITY, "PLAN USAGE", x, y);
        let checking = self.checking(&account);
        if self.config.connection(&account).is_some_and(|connection| self.can_check(&connection))
            && icon_button(p, ui, Rect::new(x + w - 26.0, y - 6.0, 26.0, 26.0), icon::REFRESH, !checking)
        {
            self.check_limits(&account, 0, true, actions);
        }
        y += 28.0;
        let known = self.limits.get(&account).filter(|limits| !limits.windows.is_empty());
        if let Some(limits) = known {
            y = limit_bars(p, limits, (x, y, w));
        }
        // Claude Code no longer answers as the app expects: said, with what it answered on the line's tooltip.
        if let Some(why) = self.check_changed(&account) {
            let line = p.layout(plan::CHANGED, theme::TINY, Some(w));
            p.text(&line, x, y, t.text_faint);
            ui.tip(id(("limits-changed", &account)), Rect::new(x, y, w, line.height()), || Tip::text(why));
            y += line.height() + 8.0;
        }
        if let Some(limits) = known {
            if let Some(age) = limits_age(limits.at, atroxabot_core::unix_now()) {
                p.label(&age, theme::TINY, x, y, t.text_faint);
                y += 26.0;
            }
            return y;
        }
        let note = if checking { "Checking…" } else { "Known after this account's next reply." };
        let note = p.layout(note, theme::SMALL, Some(w));
        p.text(&note, x, y, t.text_faint);
        y + note.height() + 16.0
    }

    /// Draws the panel in `rect`.
    pub(super) fn draw_panel(&mut self, p: &mut Painter, ui: &mut Ui, rect: Rect, actions: &mut Vec<Action>) {
        let t = p.theme;
        let lifted = Rect::new(rect.x, rect.y + 2.0, rect.w, rect.h);
        p.shadow_under(lifted, fade(t.shadow, 0.35), theme::CANVAS_RADIUS, 18.0, (rect, theme::CANVAS_RADIUS, t.bg));
        p.rect(rect, t.bg, theme::CANVAS_RADIUS);
        // Another session, another folder: its repository is read.
        if self.work_folder() != self.git.folder {
            self.refresh_git(actions);
        }
        // The whole panel scrolls as one when it is taller than the window. Within the canvas's
        // corner radius of its ends nothing is drawn, so no line pokes out past its rounded corners.
        let view = Rect::new(rect.x, rect.y + theme::CANVAS_RADIUS, rect.w, rect.h - 2.0 * theme::CANVAS_RADIUS);
        let offset = self.panel_scroll.update(ui, ui.hovered(rect));
        let clip = p.push_clip(view);
        // What scrolled out of sight is not under the mouse, wherever the mouse is.
        let mouse = ui.mouse;
        if !view.contains(mouse) {
            ui.mouse = (f32::MIN, f32::MIN);
        }
        let top = rect.y - offset;
        let (x, w) = (rect.x + 16.0, rect.w - 32.0);
        field_label(p, icon::LAYERS, "SESSION", x, top + 20.0);
        let (used, compacting) = self.draw_usage(p, ui, (x, top + 48.0, w));
        if compacting {
            self.send("/compact", false, Vec::new(), actions);
        }
        let mut y = used + 8.0;
        y = self.draw_todos(p, ui, (x, y, w));
        y = self.draw_subagents(p, ui, (x, y, w), actions);
        y = self.draw_background(p, ui, (x, y, w), actions);
        y = self.draw_limits(p, ui, (x, y, w), actions);
        p.rect(Rect::new(rect.x, y, rect.w, 1.0), t.border, 0.0);
        y += 18.0;
        field_label(p, icon::BRANCH, "GIT", x, y);
        if icon_button(p, ui, Rect::new(x + w - 26.0, y - 6.0, 26.0, 26.0), icon::REFRESH, !self.git.loading) {
            self.git.pulled_at = None;
            self.refresh_git(actions);
        }
        y += 30.0;
        // Taken out while it is drawn, as the menus and the notices need the shell.
        if let Some(status) = self.git.status.take() {
            y = self.draw_git(p, ui, (x, y, w), &status, actions);
            self.git.status.get_or_insert(status);
        } else {
            let note = if self.git.loading {
                "Reading…"
            } else if self.worktree_in_use().is_some() {
                "Its worktree was cleaned up. The next message makes it again."
            } else if self.wants_worktree() {
                "Its worktree is made with the first message."
            } else {
                "This folder is not in a git repository."
            };
            let note = p.layout(note, theme::SMALL, Some(w));
            p.text(&note, x, y, t.text_faint);
            y += note.height();
        }
        ui.mouse = mouse;
        // Room under the last line, past the corner radius the view leaves out.
        let content = y + offset - rect.y + 16.0 + theme::CANVAS_RADIUS;
        self.panel_scroll.finish(ui, content, rect.h);
        if content > rect.h {
            // It fades out at its ends rather than being cut.
            if offset > 0.5 {
                p.gradient(Rect::new(view.x, view.y, view.w, 16.0), t.bg, fade(t.bg, 0.0), 0.0);
            }
            p.gradient(Rect::new(view.x, view.bottom() - 16.0, view.w, 16.0), fade(t.bg, 0.0), t.bg, 0.0);
        }
        p.set_clip(clip);
        self.panel_scroll.bar(p, ui, rect, content);
    }

    /// The repository: its branch and what changed. Returns where it ends.
    fn draw_git(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, mut y, w): (f32, f32, f32),
        status: &GitStatus,
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        // Another branch checked out (by the agent, too): GitHub is asked about it once the status is in.
        if !self.git.loading && self.git.pulling.is_none() && self.git.pull_branch != status.branch {
            self.ask_pull(true, actions);
        }
        let pull = self.git.pull.clone().filter(|pull| pull.branch == status.branch);
        let branch = Rect::new(x, y, w, 36.0);
        if dropdown_frame(p, ui, branch, &status.branch, self.menu_open(Menu::Branch), true) {
            self.toggle_menu(Menu::Branch, branch);
        }
        let (glyph, ink) = pull.as_ref().map_or((icon::BRANCH, t.text_muted), |pull| pull_mark(&t, pull.state));
        icon::draw(p, glyph, (branch.x + 19.0, branch.y + branch.h * 0.5), 15.0, ink);
        y += 44.0;
        let sync = match (status.upstream.is_empty(), status.ahead, status.behind) {
            (true, ..) => "Not pushed anywhere yet".to_owned(),
            (false, 0, 0) => format!("Up to date with {}", status.upstream),
            (false, ahead, 0) => format!("{ahead} to push to {}", status.upstream),
            (false, 0, behind) => format!("{behind} to pull from {}", status.upstream),
            (false, ahead, behind) => format!("{ahead} to push · {behind} to pull"),
        };
        let mut sync = p.layout(&sync, theme::TINY, None);
        sync.truncate(p.fonts, w);
        p.text(&sync, x, y, t.text_faint);
        // Its pull request: a click opens its page, its title under the mouse.
        if let Some(pull) = &pull {
            y += 18.0;
            let mut line = p.layout(&pull_line(pull), theme::TINY, None);
            line.truncate(p.fonts, w);
            let at = Rect::new(x, y - 2.0, line.width(), line.height() + 4.0);
            let hovered = ui.hovered(at);
            let hover = ui.anim(id("pull-line"), f32::from(u8::from(hovered)));
            p.text(&line, x, y, mix(t.text_faint, t.text, hover));
            if !pull.title.is_empty() {
                ui.tip(id(("pull-title", pull.number)), at, || Tip::text(pull.title.clone()));
            }
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(at) {
                    actions.push(Action::OpenLink(pull.url.clone()));
                }
            }
        }
        // A session in a worktree: what it is of, and how its work stands.
        if let Some(line) = self.worktree_line() {
            y += 18.0;
            let mut line = p.layout(&line, theme::TINY, None);
            line.truncate(p.fonts, w);
            p.text(&line, x, y, t.text_faint);
        }
        y += 28.0;

        let changes =
            if status.files.is_empty() { "CHANGES".to_owned() } else { format!("CHANGES  {}", status.files.len()) };
        p.label(&changes, theme::CAPTION, x, y, t.text_muted);
        let total = status.files.iter().fold((0, 0), |sum, file| (sum.0 + file.added, sum.1 + file.removed));
        counts(p, total, x + w, y);
        y += 24.0;

        // The files, scrolling with the rest of the panel: only those in sight are drawn.
        if status.files.is_empty() {
            p.label("Nothing changed", theme::SMALL, x, y + 4.0, t.text_faint);
            y += 24.0;
        }
        let sight = p.clip();
        let mut open = None;
        for file in &status.files {
            let row = Rect::new(x - 8.0, y, w + 16.0, FILE_H - 2.0);
            y += FILE_H;
            if row.bottom() < sight.y || row.y > sight.bottom() {
                continue;
            }
            let hovered = ui.hovered(row);
            let hover = ui.anim(id(("changed", &file.path)), f32::from(u8::from(hovered)));
            p.rect(row, fade(t.hover, hover), theme::RADIUS_SM);
            let mid = row.y + row.h * 0.5;
            p.label(file.change.letter(), theme::CAPTION, row.x + 9.0, mid - 8.0, change_ink(&t, file.change));
            let left = counts(p, (file.added, file.removed), row.right() - 8.0, mid - 7.0);
            // Its name, then faintly where it is.
            let (folder, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
            let room = left - row.x - 34.0;
            let mut name = p.layout(name, theme::SMALL, None);
            name.truncate(p.fonts, room);
            p.text(&name, row.x + 26.0, mid - name.height() * 0.5, mix(t.text_muted, t.text, 0.5 + 0.5 * hover));
            let mut folder = p.layout(folder, theme::TINY, None);
            folder.truncate(p.fonts, room - name.width() - 8.0);
            p.text(&folder, row.x + 34.0 + name.width(), mid - folder.height() * 0.5 + 0.5, t.text_faint);
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(row) {
                    open = Some(file.clone());
                }
            }
        }
        if let Some(file) = open {
            actions.push(Action::Git { folder: self.git.folder.clone(), job: Job::Diff(file.clone()) });
            self.modal = Some(Modal::Diff(Box::new(DiffView::new(file))));
        }
        y
    }
}

/// The icon of a branch on a pull request that stands at `state`, and its ink:
/// green while open, as a diff's added lines, purple once merged, red once
/// closed unmerged.
fn pull_mark(t: &Palette, state: PullState) -> (char, Color) {
    match state {
        PullState::Open => (icon::PULL, t.positive),
        PullState::Draft => (icon::PULL_DRAFT, t.text_muted),
        PullState::Merged => (icon::MERGE, t.merged),
        PullState::Closed => (icon::PULL_CLOSED, t.danger),
    }
}

/// The line under the branch that names its pull request.
fn pull_line(pull: &PullRequest) -> String {
    let number = pull.number;
    match pull.state {
        PullState::Open => format!("Pull request #{number}, open"),
        PullState::Draft => format!("Draft pull request #{number}"),
        PullState::Merged => format!("Pull request #{number}, merged"),
        PullState::Closed => format!("Pull request #{number}, closed"),
    }
}

/// What the context holds, as a card: a grid of a hundred cells, each a hundredth of a `window`
/// of that many tokens (0 when unknown: then of what is held), and under it each kind with its
/// tokens and its share, what the larger ones are made of, the room kept for summarising and
/// what is free.
fn context_tip(parts: &[ContextPart], window: u64) -> Tip {
    if parts.is_empty() {
        return Tip::text("What the context holds is known after the agent's next reply.");
    }
    let (held, kept): (Vec<&ContextPart>, Vec<&ContextPart>) = parts.iter().partition(|part| !part.reserved);
    let used: u64 = held.iter().map(|part| part.tokens).sum();
    let reserved: u64 = kept.iter().map(|part| part.tokens).sum();
    let whole = window.max(used + reserved);
    let sizes: Vec<u64> = held.iter().map(|part| part.tokens).collect();
    let marks: Vec<Mark> = shades(&sizes).into_iter().map(Mark::Held).collect();
    let figure: Vec<(u64, Mark)> = sizes.iter().copied().zip(marks.iter().copied()).collect();
    let said = |tokens: u64| format!("{} · {}", compact(tokens), share(tokens, whole));
    let mut rows = Vec::new();
    for (part, mark) in held.iter().zip(marks) {
        rows.push(Row::new(&part.name, said(part.tokens)).marked(mark));
        // The skills it lists are named where they are loaded; of the rest, the largest say enough.
        let most = match part.name.as_str() {
            ContextPart::SKILLS => 0,
            "Messages" => 5,
            _ => 3,
        };
        let mut inner: Vec<&ContextPart> = part.parts.iter().collect();
        inner.sort_by_key(|inner| std::cmp::Reverse(inner.tokens));
        rows.extend(inner.iter().take(most).map(|inner| Row::new(&inner.name, compact(inner.tokens)).inner()));
        if most > 0 && inner.len() > most {
            rows.push(Row::new(format!("{} more", inner.len() - most), "").inner());
        }
    }
    rows.extend(kept.iter().map(|part| Row::new(&part.name, said(part.tokens)).marked(Mark::Reserved)));
    if whole > used + reserved {
        rows.push(Row::new("Free space", said(whole - used - reserved)).marked(Mark::Free));
    }
    let sum = if window > 0 { format!("{} full", share(used, window)) } else { compact(used) };
    Tip { figure: Figure::Cells(cells(&figure, reserved, whole)), rows, ..Tip::card("Context", sum) }
}

/// Where the session's tokens went, as a card: one bar in four parts, as the statistics draw a
/// period's, and each part with its tokens and its share.
fn tokens_tip(total: &Tally) -> Tip {
    let fresh = total.input.saturating_sub(total.cached + total.written);
    let parts = [
        ("Output", total.output, 1.0),
        ("New input", fresh, 0.62),
        ("Written to cache", total.written, 0.36),
        ("Read from cache", total.cached, 0.17),
    ];
    let all = total.tokens().max(1);
    let bar = parts.iter().map(|(_, tokens, shade)| (*tokens as f32 / all as f32, Mark::Held(*shade))).collect();
    let rows = parts
        .iter()
        .map(|(name, tokens, shade)| {
            Row::new(*name, format!("{} · {}", compact(*tokens), share(*tokens, all))).marked(Mark::Held(*shade))
        })
        .collect();
    let plural = |count: u64, one: &str, many: &str| format!("{count} {}", if count == 1 { one } else { many });
    let note = format!(
        "{} to {}. What is read from the cache counts about a tenth.",
        plural(total.replies, "reply", "replies"),
        plural(total.prompts, "message", "messages")
    );
    Tip { figure: Figure::Bar(bar), rows, note, ..Tip::card("Tokens", compact(total.tokens())) }
}

/// What a tool is shown as: its name, an MCP server's tool with its server behind it.
fn tool_label(name: &str) -> String {
    match name.strip_prefix("mcp__").and_then(|rest| rest.split_once("__")) {
        Some((server, tool)) if !tool.is_empty() => format!("{tool} · {server}"),
        _ => name.to_owned(),
    }
}

/// The session's tool calls, as a card: a ring of the tools called the most, how many calls
/// failed and how many were a subagent's beside it, and under it each tool with its calls and
/// its share. Past [`TOOLS_NAMED`] tools, the rest count as one.
fn tools_tip(calls: &Calls) -> Tip {
    let total = calls.total();
    if total == 0 {
        return Tip::text("No tool was called yet.");
    }
    let named = calls.tools.len().min(TOOLS_NAMED);
    let (first, rest) = calls.tools.split_at(named);
    let said = |count: u64| format!("{count} · {}", share(count, total));
    let mut parts = Vec::new();
    let mut rows = Vec::new();
    for (rank, tool) in first.iter().enumerate() {
        let mark = Mark::Held(SHADES[rank.min(SHADES.len() - 1)]);
        parts.push((tool.calls as f32 / total as f32, mark));
        rows.push(Row::new(tool_label(&tool.name), said(tool.calls)).marked(mark));
        if tool.errors > 0 {
            rows.push(Row::new(format!("{} failed", tool.errors), "").inner());
        }
    }
    if !rest.is_empty() {
        let others: u64 = rest.iter().map(|tool| tool.calls).sum();
        let mark = Mark::Held(SHADES[SHADES.len() - 1] * 0.7);
        parts.push((others as f32 / total as f32, mark));
        let name = if rest.len() == 1 { "1 more tool".to_owned() } else { format!("{} more tools", rest.len()) };
        rows.push(Row::new(name, said(others)).marked(mark));
    }
    let none = |count: u64, said: String| if count == 0 { "None".to_owned() } else { said };
    let failed = calls.failed();
    let beside = vec![
        ("Failed".to_owned(), none(failed, said(failed))),
        ("By subagents".to_owned(), none(calls.delegated, calls.delegated.to_string())),
    ];
    let tools = if calls.tools.len() == 1 { "1 tool".to_owned() } else { format!("{} tools", calls.tools.len()) };
    Tip { figure: Figure::Ring { parts, middle: compact(total), beside }, rows, ..Tip::card("Tool calls", tools) }
}

/// The skills the conversation holds, as a card: each by name, the newest first, with who asked
/// for it (the user, or the agent on its own), how long ago, and what it is for as `line` says;
/// then how many more of the `on_hand` the agent has are not loaded.
fn skills_tip(skills: &[Loaded], on_hand: usize, line: impl Fn(&str) -> Option<String>) -> Tip {
    let rows = skills.iter().take(SKILLS_NAMED).map(|skill| {
        let when = match skill.turns {
            0 => "latest turn".to_owned(),
            1 => "1 turn ago".to_owned(),
            turns => format!("{turns} turns ago"),
        };
        let value = if skill.times > 1 { format!("×{} · {when}", skill.times) } else { when };
        let who = if skill.asked { "You asked for it." } else { "The agent picked it." };
        let detail = line(&skill.name).map_or_else(|| who.to_owned(), |line| format!("{who} {line}"));
        Row {
            detail,
            ..Row::new(&skill.name, value).marked(Mark::Icon(if skill.asked { icon::USER } else { icon::SPARKLES }))
        }
    });
    let rows: Vec<Row> = rows.collect();
    let unnamed = skills.len().saturating_sub(SKILLS_NAMED);
    let spare = on_hand.saturating_sub(skills.len());
    let note = match (skills.is_empty(), unnamed, spare) {
        (true, ..) => "The agent loads one when a task fits it. A message that starts with / picks one.".to_owned(),
        (false, 0, 0) => String::new(),
        (false, 0, spare) => format!("{spare} more on hand, not loaded."),
        (false, unnamed, 0) => format!("And {unnamed} more."),
        (false, unnamed, spare) => format!("And {unnamed} more. {spare} more on hand, not loaded."),
    };
    let (sum, text) = match skills.len() {
        0 => (format!("{on_hand} on hand"), "None is loaded in this conversation yet.".to_owned()),
        loaded => (format!("{loaded} loaded"), String::new()),
    };
    Tip { text, rows, note, ..Tip::card("Skills", sum) }
}

/// What the session cost, as a card: each model that answered with what it cost and the tokens
/// it used, and one bar of their shares when there is more than one.
fn cost_tip(models: &[(String, Tally)], total: f64) -> Tip {
    let priced: Vec<&(String, Tally)> = models.iter().filter(|(_, tally)| tally.cost > 0.0).collect();
    let all: f64 = priced.iter().map(|(_, tally)| tally.cost).sum();
    let mut order: Vec<usize> = (0..priced.len()).collect();
    order.sort_by(|a, b| priced[*b].1.cost.total_cmp(&priced[*a].1.cost));
    let mut bar = Vec::new();
    let mut rows = Vec::new();
    for (rank, at) in order.into_iter().enumerate() {
        let (model, tally) = priced[at];
        let mark = Mark::Held(SHADES[rank.min(SHADES.len() - 1)]);
        bar.push(((tally.cost / all.max(f64::MIN_POSITIVE)) as f32, mark));
        rows.push(Row::new(model, money(tally.cost)).marked(mark));
        rows.push(Row::new(format!("{} tokens", compact(tally.tokens())), "").inner());
    }
    let figure = if bar.len() > 1 { Figure::Bar(bar) } else { Figure::None };
    Tip { figure, rows, ..Tip::card("Cost", money(total)) }
}

/// The tooltip of a task: its subject in full, then what the agent wrote of it.
fn todo_tip(todo: &Todo) -> Tip {
    let detail = todo.detail.trim();
    let text = if detail.is_empty() {
        todo.subject.clone()
    } else {
        format!(
            "{}

{detail}",
            todo.subject
        )
    };
    Tip::text(text)
}

#[cfg(test)]
mod tests {
    use atroxabot_core::{Agent, Config};

    use super::*;

    #[test]
    fn tooltips_say_what_a_row_cuts_short() {
        let todo = Todo { subject: "Fix it".into(), detail: " In the parser ".into(), ..Todo::default() };
        assert_eq!(
            todo_tip(&todo).text,
            "Fix it

In the parser"
        );
        assert_eq!(todo_tip(&Todo { subject: "Fix it".into(), ..Todo::default() }).text, "Fix it");
    }

    /// A card's rows, as (name, value, whether it is part of the one above).
    fn rows(tip: &Tip) -> Vec<(&str, &str, bool)> {
        tip.rows.iter().map(|row| (row.name.as_str(), row.value.as_str(), row.inner)).collect()
    }

    #[test]
    fn the_context_opens_into_what_it_holds() {
        let made_of =
            |parts: &[(&str, u64)]| parts.iter().map(|(name, tokens)| ContextPart::new(*name, *tokens)).collect();
        let parts = [
            ContextPart::new("System prompt", 4_000),
            ContextPart { parts: made_of(&[("pdf", 300), ("docx", 100)]), ..ContextPart::new("Skills", 400) },
            ContextPart {
                parts: made_of(&[("Replies", 1_000), ("Tool results", 6_000), ("Your messages", 1_000)]),
                ..ContextPart::new("Messages", 8_000)
            },
            ContextPart { reserved: true, ..ContextPart::new("Autocompact buffer", 10_000) },
        ];
        let tip = context_tip(&parts, 200_000);
        assert_eq!((tip.title.as_str(), tip.sum.as_str(), tip.beside), ("Context", "6% full", true));
        let said = [
            ("System prompt", "4.0k · 2%", false),
            ("Skills", "400 · <1%", false),
            ("Messages", "8.0k · 4%", false),
            ("Tool results", "6.0k", true),
            ("Replies", "1.0k", true),
            ("Your messages", "1.0k", true),
            ("Autocompact buffer", "10.0k · 5%", false),
            ("Free space", "177.6k · 89%", false),
        ];
        assert_eq!(rows(&tip), said, "the skills it lists are named where they are loaded, not here");
        // The largest is drawn the strongest; each row wears what stands for it in the grid.
        let marks: Vec<_> = tip.rows.iter().filter_map(|row| row.mark).collect();
        let (strong, mid, faint) = (Mark::Held(SHADES[0]), Mark::Held(SHADES[1]), Mark::Held(SHADES[2]));
        assert_eq!(marks, [mid, faint, strong, Mark::Reserved, Mark::Free]);
        let Figure::Cells(grid) = &tip.figure else { panic!("no grid") };
        let count = |mark: Mark| grid.iter().filter(|cell| **cell == mark).count();
        assert_eq!(
            (grid.len(), count(mid), count(faint), count(strong)),
            (CELLS, 2, 1, 4),
            "what holds anything shows"
        );
        assert_eq!((count(Mark::Free), count(Mark::Reserved)), (88, 5));
        assert_eq!(grid[CELLS - 5..], [Mark::Reserved; 5], "what is kept free is at the grid's end");

        // No window known: the grid is of what is held, and nothing is free.
        let tip = context_tip(&parts[..3], 0);
        assert_eq!(tip.sum, "12.4k");
        assert!(tip.rows.iter().all(|row| row.name != "Free space"), "no window, no free space");
        let Figure::Cells(grid) = &tip.figure else { panic!("no grid") };
        assert!(grid.iter().all(|cell| matches!(cell, Mark::Held(_))));
        let unknown = context_tip(&[], 200_000);
        assert!(unknown.rows.is_empty() && !unknown.text.is_empty(), "not known yet: a line says when it will be");

        // A grid never has more cells than it has, however the shares round.
        let many: Vec<(u64, Mark)> = (0..150).map(|_| (10, Mark::Held(1.0))).collect();
        assert_eq!(cells(&many, 600, 1_500).len(), CELLS);
        assert_eq!(cells(&[], 0, 0), vec![Mark::Free; CELLS]);
        assert_eq!(
            (share(0, 10), share(1, 1_000), share(1, 3), share(5, 0)),
            ("0%".into(), "<1%".into(), "33%".into(), "500%".into())
        );
        assert_eq!(shades(&[5, 9, 9, 1]), [SHADES[2], SHADES[0], SHADES[1], SHADES[3]]);
    }

    #[test]
    fn the_numbers_open_into_what_they_are_made_of() {
        let total = Tally {
            input: 90_000,
            output: 10_000,
            cached: 60_000,
            written: 20_000,
            replies: 1,
            prompts: 2,
            ..Tally::default()
        };
        let tip = tokens_tip(&total);
        let said = [
            ("Output", "10.0k · 10%", false),
            ("New input", "10.0k · 10%", false),
            ("Written to cache", "20.0k · 20%", false),
            ("Read from cache", "60.0k · 60%", false),
        ];
        assert_eq!((rows(&tip), tip.sum.as_str()), (said.to_vec(), "100.0k"));
        assert!(tip.note.starts_with("1 reply to 2 messages."));
        let Figure::Bar(bar) = &tip.figure else { panic!("no bar") };
        assert!((bar.iter().map(|(share, _)| share).sum::<f32>() - 1.0).abs() < 1e-5);

        // The tools called the most are named; the rest count as one, and what failed is said under its tool.
        let tool =
            |name: &str, calls: u64, errors: u64| atroxabot_core::stats::ToolStat { name: name.into(), calls, errors };
        let mut calls = Calls { delegated: 4, ..Calls::default() };
        calls.tools = vec![tool("Bash", 40, 2), tool("Read", 30, 0), tool("mcp__github__create_issue", 10, 0)];
        calls.tools.extend((0..5).map(|n| tool(&format!("t{n}"), 4, 0)));
        let tip = tools_tip(&calls);
        let said = [
            ("Bash", "40 · 40%", false),
            ("2 failed", "", true),
            ("Read", "30 · 30%", false),
            ("create_issue · github", "10 · 10%", false),
            ("t0", "4 · 4%", false),
            ("t1", "4 · 4%", false),
            ("t2", "4 · 4%", false),
            ("2 more tools", "8 · 8%", false),
        ];
        assert_eq!((rows(&tip), tip.sum.as_str()), (said.to_vec(), "8 tools"));
        let Figure::Ring { parts, middle, beside } = &tip.figure else { panic!("no ring") };
        assert_eq!((parts.len(), middle.as_str()), (TOOLS_NAMED + 1, "100"));
        assert!((parts.iter().map(|(share, _)| share).sum::<f32>() - 1.0).abs() < 1e-5, "the ring closes");
        let beside: Vec<_> = beside.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect();
        assert_eq!(beside, [("Failed", "2 · 2%"), ("By subagents", "4")]);
        assert_eq!(tools_tip(&Calls::default()).text, "No tool was called yet.");
        assert_eq!(tool_label("mcp__files"), "mcp__files");

        // What each model cost, the dearest first; one model needs no bar.
        let cost = |cost: f64| Tally { cost, input: 1_000, ..Tally::default() };
        let models = [("haiku".to_owned(), cost(0.5)), ("fable".to_owned(), cost(1.5)), ("free".to_owned(), cost(0.0))];
        let tip = cost_tip(&models, 2.0);
        let said = [
            ("fable", "$1.50", false),
            ("1.0k tokens", "", true),
            ("haiku", "$0.50", false),
            ("1.0k tokens", "", true),
        ];
        assert_eq!((rows(&tip), tip.sum.as_str()), (said.to_vec(), "$2.00"));
        assert_eq!(tip.figure, Figure::Bar(vec![(0.75, Mark::Held(SHADES[0])), (0.25, Mark::Held(SHADES[1]))]));
        assert_eq!(cost_tip(&models[..1], 0.5).figure, Figure::None);
    }

    #[test]
    fn the_skills_a_conversation_holds_are_named() {
        let skill = |name: &str, asked: bool, turns: u32, times: u32| Loaded { name: name.into(), asked, turns, times };
        let line = |name: &str| (name == "pdf").then(|| "Read and fill PDFs.".to_owned());
        let held = [skill("pdf", true, 0, 2), skill("fstack-extras:cleanup", false, 1, 1), skill("docx", false, 4, 1)];
        let tip = skills_tip(&held, 12, line);
        assert_eq!((tip.title.as_str(), tip.sum.as_str()), ("Skills", "3 loaded"));
        let said: Vec<_> =
            tip.rows.iter().map(|row| (row.name.as_str(), row.value.as_str(), row.detail.as_str())).collect();
        let named = [
            ("pdf", "×2 · latest turn", "You asked for it. Read and fill PDFs."),
            ("fstack-extras:cleanup", "1 turn ago", "The agent picked it."),
            ("docx", "4 turns ago", "The agent picked it."),
        ];
        assert_eq!(said, named);
        assert_eq!(tip.rows[0].mark, Some(Mark::Icon(icon::USER)), "who asked is said by an icon too");
        assert_eq!(tip.note, "9 more on hand, not loaded.");
        assert_eq!(skills_tip(&held, 3, line).note, "", "nothing more to say");

        // None loaded: what is on hand, and how one gets loaded.
        let none = skills_tip(&[], 12, line);
        assert_eq!((none.sum.as_str(), none.rows.len()), ("12 on hand", 0));
        assert!(none.text.starts_with("None is loaded") && none.note.contains("starts with /"));
        // More than a card names: the rest are counted.
        let many: Vec<Loaded> = (0..SKILLS_NAMED + 2).map(|n| skill(&format!("s{n}"), false, 0, 1)).collect();
        let tip = skills_tip(&many, 0, line);
        assert_eq!((tip.rows.len(), tip.note.as_str()), (SKILLS_NAMED, "And 2 more."));
    }

    #[test]
    fn a_large_context_says_how_long_it_stays_cached() {
        // Small, or not known: nothing to say.
        assert_eq!(cache_note(CACHE_MATTERS - 1, 5_000, 1_000), None);
        assert_eq!(cache_note(400_000, 0, 1_000), None);
        // Minutes left are rounded up, so the last one reads "1", never "0".
        assert_eq!(cache_note(400_000, 4_600, 1_000), Some(("Cached for 60 more min".into(), false)));
        assert_eq!(cache_note(400_000, 1_001, 1_000), Some(("Cached for 1 more min".into(), false)));
        assert_eq!(cache_note(400_000, 1_000, 1_000), Some(("No longer cached".into(), true)));
        assert!(cache_tip(412_300, true).text.contains("412.3k") && cache_tip(412_300, false).text.contains("tenth"));
    }

    #[test]
    fn limit_windows_are_named_as_claude_code_names_them() {
        let shown = |name: &str, label: &str| {
            window_name(&LimitWindow { name: name.into(), label: label.into(), ..LimitWindow::default() })
        };
        let plain = ["five_hour", "seven_day", "seven_day_overage_included", "seven_day_opus", "monthly_cap"]
            .map(|name| shown(name, ""));
        assert_eq!(plain, ["5-hour limit", "Weekly limit", "Weekly, Fable", "Weekly, Opus", "monthly cap"]);
        // A check names the model of a week of its own: it may be another one day.
        assert_eq!(shown("seven_day_overage_included", "Fable 2"), "Weekly, Fable 2");
        assert_eq!(shown("monthly_cap", "Credits"), "Credits");
    }

    #[test]
    fn limits_that_stood_a_while_say_since_when() {
        let now = 1_000_000;
        assert_eq!(limits_age(now, now), None, "just reported");
        assert_eq!(limits_age(now - FRESH + 1, now), None, "still fresh");
        assert_eq!(limits_age(now - FRESH, now).as_deref(), Some("Reported 10m ago"));
        assert_eq!(limits_age(now - 15 * 3600, now).as_deref(), Some("Reported 15h ago"));
        assert_eq!(limits_age(now + 60, now), None, "a clock that went back");
        assert_eq!(limits_age(0, now).as_deref(), Some("Kept from an earlier run"));
    }

    #[test]
    fn the_panel_follows_git() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.refresh_git(&mut actions);
        assert!(actions.is_empty(), "nothing is read while the panel is closed");
        shell.pending_folder = "/work".into();
        shell.toggle_panel(&mut actions);
        assert!(actions.iter().any(|a| matches!(a, Action::Git { folder, job: Job::Refresh } if folder == "/work")));

        let status = GitStatus { branch: "main".into(), ..GitStatus::default() };
        let report = |status: &GitStatus| Report::Status { status: Some(status.clone()), problem: None };
        shell.git_report("/elsewhere", report(&status));
        assert!(shell.git.status.is_none(), "an answer about another folder is dropped");
        shell.git_report("/work", report(&status));
        assert_eq!(shell.git.status.as_ref().map(|s| s.branch.as_str()), Some("main"));
        assert!(!shell.git.loading);

        actions.clear();
        shell.switch_branch("main", &mut actions);
        assert!(actions.is_empty(), "already there");
        shell.switch_branch("side", &mut actions);
        assert!(matches!(&actions[..], [Action::Git { job: Job::Switch(branch), .. }] if branch == "side"));
    }

    #[test]
    fn the_branch_shows_its_pull_request() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.pending_folder = "/work".into();
        shell.toggle_panel(&mut actions);
        let pulls =
            |actions: &[Action]| actions.iter().filter(|a| matches!(a, Action::Git { job: Job::Pull, .. })).count();
        assert_eq!(pulls(&actions), 0, "a new folder: asked about once its status is in");
        let status = GitStatus { branch: "side".into(), ..GitStatus::default() };
        shell.git_report("/work", Report::Status { status: Some(status), problem: None });
        shell.ask_pull(false, &mut actions);
        assert_eq!(pulls(&actions), 1);
        assert_eq!(shell.git.pull_branch, "side");

        // One question at a time, and not again a moment later.
        shell.refresh_git(&mut actions);
        assert_eq!(pulls(&actions), 1, "one is out");
        let pull = PullRequest {
            branch: "side".into(),
            number: 12,
            state: PullState::Draft,
            title: "Faster parser".into(),
            url: "https://github.com/o/r/pull/12".into(),
        };
        shell.git_report("/elsewhere", Report::Pull { branch: "side".into(), pull: Some(pull.clone()) });
        assert!(shell.git.pull.is_none() && shell.git.pulling.is_some(), "about another folder: dropped");
        shell.git_report("/work", Report::Pull { branch: "side".into(), pull: Some(pull.clone()) });
        assert_eq!((shell.git.pull.as_ref(), shell.git.pulling.as_ref()), (Some(&pull), None));
        shell.refresh_git(&mut actions);
        assert_eq!(pulls(&actions), 1, "asked a moment ago");
        shell.ask_pull(true, &mut actions);
        assert_eq!(pulls(&actions), 2, "the refresh button asks anyway");

        assert_eq!(pull_line(&pull), "Draft pull request #12");
        let t = theme::BLACK;
        assert_eq!(pull_mark(&t, PullState::Open), (icon::PULL, t.positive));
        assert_eq!(pull_mark(&t, PullState::Closed).0, icon::PULL_CLOSED);
    }
}
