//! The side panel, right of the session: what the session used and how full
//! its context is, the agent's task list and the session's subagents, where
//! the account's plan limits stand (or what an API provider's account has
//! left, where it tells: `balance.rs`), and its folder's git repository
//! (the branch, the pull request it is on, what changed and the commits that
//! wait to be pushed: committing and pushing are the agent's to do). A changed
//! file opens as a diff, a modal, and so does what a commit changed.

#![expect(clippy::many_single_char_names, reason = "p, t, x, y and w are the drawing code's names everywhere")]

use std::time::{Duration, Instant};

use atroxabot_core::git::{Change, Commit, GitFile, GitStatus, Job, PullRequest, PullState, Report};
use atroxabot_core::skills::Loaded;
use atroxabot_core::stats::{Calls, Tally};
use atroxabot_core::{Connection, ConnectionKind, ContextPart, LimitWindow, Limits, Todo, TodoState, compact};
use winit::window::CursorIcon;

use super::change::Touched;
use super::menu::Menu;
use super::plan;
use super::stats::token_parts;
use super::thread::{Thread, agent_mark, tool_icon};
use super::widgets::{Scroll, field_label, modal};
use super::{Modal, Shell, ago, money, ran_on, until};
use crate::app::Action;
use crate::paint::{Color, Painter, Rect, fade, mix};
use crate::text::{Style, TextLayout};
use crate::theme::{self, Palette};
use crate::tip::{Figure, Mark, Row, Tip};
use crate::ui::{Ui, icon, icon_button, id};

/// The panel's width.
pub(super) const WIDTH: f32 = 320.0;
/// Height of a changed file's row, and of a commit's.
const FILE_H: f32 = 30.0;
/// How many of the commits that wait to be pushed are listed before the rest is asked for.
const COMMITS_SHOWN: usize = 5;
/// How long GitHub is not asked again about the branch's pull request
/// when the repository is read again by itself (the window coming back,
/// a turn ending); the refresh button and another branch always ask.
const PULL_AGAIN: Duration = Duration::from_secs(20);
/// How long after it was read the repository is left alone while the agent works in it, at the least…
const READ_AGAIN: Duration = Duration::from_secs(2);
/// …and in how many times what reading it takes: a large one is read less often.
const READ_SHARE: u32 = 5;
/// Height of a line of a diff.
const LINE_H: f32 = 19.0;
/// What a tab in a diff's line is drawn as.
const TAB: &str = "    ";
/// Most tasks of the agent's list shown at once.
const TASKS_SHOWN: usize = 8;
/// A control in `at` that stops a task: a small square, as the message
/// box's own stop shows. Returns whether it was clicked.
pub(super) fn stop_control(p: &mut Painter, ui: &mut Ui, at: Rect, key: u64) -> bool {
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

/// Most subagents listed until all are asked for, and most of what runs in the background.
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
/// The least of a ring a part takes that holds anything: a sliver that still shows.
const LEAST_SHARE: f32 = 0.016;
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
pub(super) fn link(p: &mut Painter, ui: &mut Ui, words: &str, (right, y): (f32, f32)) -> bool {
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

/// A line of what the session used: its name, and what it comes to at the right, in `ink`. It is washed
/// under the mouse, as what opens into more is. Returns where it is, for its tooltip.
pub(super) fn usage_row(
    p: &mut Painter,
    ui: &mut Ui,
    (x, y, w): (f32, f32, f32),
    (name, value): (&str, &str),
    ink: Color,
) -> Rect {
    let t = p.theme;
    let row = Rect::new(x - 8.0, y - 3.0, w + 16.0, 24.0);
    let hover = ui.anim(id(("usage", name)), f32::from(u8::from(ui.hovered(row))));
    p.rect(row, fade(t.hover, hover), theme::RADIUS_SM);
    p.label(name, theme::SMALL, x, y, mix(t.text_muted, t.text, hover));
    let value = p.layout(value, theme::SMALL, None);
    p.text(&value, x + w - value.width(), y, ink);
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

/// The parts of a ring that stands for `whole` tokens: each of `held` (its tokens and its mark)
/// in order from the top, then what is free, then what is `reserved` at its end, so that the
/// ring fills towards what is kept free. What holds anything shows as a sliver at least
/// ([`LEAST_SHARE`]), at the cost of the largest.
fn ring_parts(held: &[(u64, Mark)], reserved: u64, whole: u64) -> Vec<(f32, Mark)> {
    let of = |tokens: u64| if tokens > 0 { (tokens as f32 / whole.max(1) as f32).max(LEAST_SHARE) } else { 0.0 };
    let mut shares: Vec<f32> = held.iter().map(|(tokens, _)| of(*tokens)).collect();
    let mut kept = of(reserved);
    let over = shares.iter().sum::<f32>() + kept - 1.0;
    if over > 0.0
        && let Some(most) = shares.iter_mut().max_by(|a, b| a.total_cmp(b))
    {
        *most = (*most - over).max(LEAST_SHARE);
    }
    // More slivers than a ring has room for: all of them give way alike.
    let all = shares.iter().sum::<f32>() + kept;
    if all > 1.0 {
        for share in &mut shares {
            *share /= all;
        }
        kept /= all;
    }
    let free = (1.0 - shares.iter().sum::<f32>() - kept).max(0.0);
    let mut parts: Vec<(f32, Mark)> = shares.into_iter().zip(held).map(|(share, (_, mark))| (share, *mark)).collect();
    parts.retain(|(share, _)| *share > 0.0);
    parts.extend([(free, Mark::Free), (kept, Mark::Reserved)].into_iter().filter(|(share, _)| *share > 0.0));
    parts
}

/// Space inside a box of the panel: at its sides, over its heading and under its last row.
const PAD: f32 = 16.0;
const OVER: f32 = 14.0;
const UNDER: f32 = 8.0;

/// The panel's boxes, one under the other: each is as tall as what is in it turns out to be, and is drawn
/// under that once it is known. One that comes, goes or grows has those under it glide to their places.
struct Boxes {
    /// Where the first begins, and how wide they are.
    top: f32,
    x: f32,
    w: f32,
    /// How far down the next one goes, from the top.
    next: f32,
}

/// A box being filled: what it is, where the drawing was, and where it begins on the screen.
#[derive(Clone, Copy)]
struct Open {
    key: &'static str,
    since: usize,
    y: f32,
}

impl Boxes {
    /// Begins the box `key`. What is in it starts at its `y`.
    fn open(&self, p: &Painter, ui: &mut Ui, key: &'static str) -> Open {
        let y = self.top + ui.glide(id(("panel-box", key)), self.next).round();
        Open { key, since: p.here(), y }
    }

    /// Where the inside of `open` is: its left, its top and its width.
    fn inside(&self, open: Open) -> (f32, f32, f32) {
        (self.x + PAD, open.y, self.w - 2.0 * PAD)
    }

    /// Ends the box `open`, what is in it having come to `end`. One with nothing in it is not there.
    fn close(&mut self, p: &mut Painter, ui: &mut Ui, open: Open, end: f32) {
        let tall = end - open.y;
        if tall <= 0.0 {
            return;
        }
        let tall = tall + UNDER;
        let shown = Rect::new(self.x, open.y, self.w, ui.glide(id(("panel-tall", open.key)), tall).round());
        p.clip_since(open.since, shown);
        p.under(open.since, |p| p.sheet(shown));
        let there = ui.arrive(id(("panel-there", open.key)));
        p.fade_since(open.since, there);
        self.next += tall + theme::GAP;
    }
}

/// The heading of a box of the panel, with `count` at the right. Returns where its rows start.
pub(super) fn section(p: &mut Painter, (x, y, w): (f32, f32, f32), caption: &str, count: &str) -> f32 {
    let t = p.theme;
    let y = y + OVER;
    field_label(p, caption, x, y);
    let count = p.layout(count, theme::TINY, None);
    p.text(&count, x + w - count.width(), y + 1.0, t.text_faint);
    y + 26.0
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
    /// When it was last asked for, and how long that took.
    read_at: Option<Instant>,
    took: Duration,
    /// Something happened while it was read: it is read once more.
    again: bool,
    /// The agent did something that may have changed the repository since it was read.
    stale: bool,
    /// The remotes are being asked what they have.
    fetching: bool,
    /// The pull request of the branch GitHub was last asked about.
    pub pull: Option<PullRequest>,
    /// The branch the last question was about: another one checked out asks again.
    pub pull_branch: String,
    /// The folder a question to GitHub is out for.
    pulling: Option<String>,
    /// When GitHub was last asked.
    pulled_at: Option<Instant>,
    /// All the commits that wait to be pushed are listed, not only the newest few.
    pub all_unpushed: bool,
    /// So are all those of the last day that wait no more.
    pub all_pushed: bool,
}

impl GitView {
    /// The tool called `name` is done in the open session: the panel follows what it did to the repository.
    pub fn tool_ran(&mut self, name: &str) {
        self.stale |= may_change(name);
    }

    /// Whether the repository is to be read again by itself.
    fn due(&self) -> bool {
        let rested =
            || self.read_at.is_none_or(|at| at.elapsed() >= self.took + READ_AGAIN.max(self.took * READ_SHARE));
        !self.loading && (self.again || (self.stale && rested()))
    }
}

/// What a [`DiffView`] shows the diff of.
enum Shown {
    /// A changed file.
    File(GitFile),
    /// A commit: all it changed.
    Commit(Commit),
}

/// A changed file's diff or a commit's, open as a modal.
pub(super) struct DiffView {
    of: Shown,
    /// Its page on the web, where it has one.
    page: Option<String>,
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
        return match name {
            _ if name.starts_with("seven_day") => format!("Weekly, {}", window.label),
            _ if name.starts_with("five_hour") => format!("5-hour, {}", window.label),
            _ => window.label.clone(),
        };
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
/// no longer fresh: news of an account comes with its replies and when it
/// is asked (`plan.rs`), so numbers that have stood a while say since when.
fn limits_age(at: u64, now: u64) -> Option<String> {
    if at == 0 {
        return Some("Kept from an earlier run".to_owned());
    }
    (now.saturating_sub(at) >= FRESH).then(|| format!("Reported {} ago", ago(now, at)))
}

/// How long the window of a plan's limits called `name` lasts, in seconds, where its name
/// says: Claude Code's `five_hour` and `seven_day` (also a model's own week, `seven_day_opus`),
/// Codex's `300_minute` or `7_day`. `None` for one that does not say (`long_window`).
fn window_length(name: &str) -> Option<u64> {
    let mut words = name.split('_');
    let count = match words.next()? {
        "one" => 1,
        "five" => 5,
        "seven" => 7,
        digits => digits.parse::<u64>().ok()?,
    };
    let unit = match words.next()? {
        "minute" | "minutes" => 60,
        "hour" | "hours" => 3_600,
        "day" | "days" => 86_400,
        "week" | "weeks" => 604_800,
        _ => return None,
    };
    count.checked_mul(unit).filter(|length| *length > 0)
}

/// How much of `window` has passed at `now` (`0..=1`), and how many seconds it lasts: where the
/// mark on its bar stands. `None` when its name does not say how long it is, when it does not
/// say when it starts over, or when the two do not fit (it would start over later than it lasts).
fn passed(window: &LimitWindow, now: u64) -> Option<(f32, u64)> {
    let length = window_length(&window.name)?;
    let left = window.resets.checked_sub(now).filter(|left| *left > 0 && *left <= length)?;
    Some(((length - left) as f32 / length as f32, length))
}

/// What the mark on a window's bar says, in words: how much of the window has `passed` (and how
/// long it lasts) against how much of it is `used`, and whether the limit is reached before it
/// starts over if the rest goes as fast.
fn pace_line((passed, length): (f32, u64), used: f32) -> String {
    let said = format!("{:.0}% of the time has passed, {:.0}% is used.", passed * 100.0, used * 100.0);
    // Too early to say how fast it goes.
    if passed < 0.03 || used <= 0.0 {
        return said;
    }
    let gone = passed * length as f32;
    let (to_limit, left) = (gone * (1.0 - used) / used, length as f32 - gone);
    if to_limit < left {
        format!("{said} At this pace the limit is reached {}.", until(0, to_limit as u64).replace("now", "any moment"))
    } else {
        format!("{said} At this pace it lasts until it starts over.")
    }
}

/// A plan's limits as bars, one per window, each with how much is used
/// and when it starts over. A mark on a bar stands where the time is: a
/// bar that ends left of it lasts until the window starts over, and what
/// that comes to is said under the mouse. A window that started over since
/// it was last reported is shown empty. Returns where they end.
pub(super) fn limit_bars(p: &mut Painter, ui: &mut Ui, limits: &Limits, (x, mut y, w): (f32, f32, f32)) -> f32 {
    let t = p.theme;
    let now = atroxabot_core::unix_now();
    for window in &limits.windows {
        let over = window.resets > 0 && window.resets <= now;
        let full = if over { 0.0 } else { window.used.clamp(0.0, 1.0) as f32 };
        let top = y;
        p.label(&window_name(window), theme::SMALL, x, y, t.text_muted);
        let used = p.layout(&format!("{:.0}%", full * 100.0), theme::SMALL, None);
        p.text(&used, x + w - used.width(), y, t.text);
        y += 24.0;
        p.rect(Rect::new(x, y, w, 4.0), t.hover, 2.0);
        if full > 0.0 {
            let ink = mix(t.text_muted, t.danger, ((full - 0.7) / 0.3).max(0.0));
            p.rect(Rect::new(x, y, (w * full).max(4.0), 4.0), ink, 2.0);
        }
        // Where the time is. A limit that is reached has nothing left to pace.
        if let Some(pace) = passed(window, now).filter(|_| full < 1.0) {
            let at = (x + w * pace.0).round().clamp(x + 1.0, x + w - 2.0);
            p.rect(Rect::new(at - 1.0, y - 3.0, 2.0, 10.0), t.text, 1.0);
            let row = Rect::new(x, top, w, 34.0);
            ui.tip(id(("pace", &window.name, x.to_bits(), top.to_bits())), row, || Tip::text(pace_line(pace, full)));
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

/// "+12" and "−3" ending at `right`, in the diff's colours, standing on the line of `beside`,
/// which is drawn with its top at `y`. Returns where they start.
pub(super) fn counts(
    p: &mut Painter,
    (added, removed): (u32, u32),
    right: f32,
    (beside, y): (&TextLayout, f32),
) -> f32 {
    let t = p.theme;
    let mut x = right;
    for (count, sign, ink) in [(removed, '−', t.danger), (added, '+', t.positive)] {
        if count > 0 {
            let text = p.layout(&format!("{sign}{count}"), theme::TINY, None);
            x -= text.width();
            p.text(&text, x, text.top_beside(beside, y), ink);
            x -= 6.0;
        }
    }
    x
}

impl DiffView {
    /// Page Up and Page Down: moves the diff by a page, or with `whole` to its start or its end.
    pub fn page(&mut self, down: bool, whole: bool) {
        if whole {
            self.scroll.head_for(down);
        } else {
            self.scroll.page(if down { 1.0 } else { -1.0 });
        }
    }

    /// The diff of `file`, still to be read.
    pub fn new(file: GitFile) -> Self {
        let (scroll, across) = (Scroll::default(), Scroll::default());
        Self { of: Shown::File(file), page: None, text: None, own: false, scroll, across }
    }

    /// What `commit` changed, still to be read, and its page on the web.
    pub fn of_commit(commit: Commit, page: Option<String>) -> Self {
        Self { of: Shown::Commit(commit), page, ..Self::new(GitFile::default()) }
    }

    /// What a turn did to a file, as its own edits say.
    pub fn of_turn(file: &Touched) -> Self {
        let named =
            GitFile { path: file.path.clone(), change: Change::Modified, added: file.added, removed: file.removed };
        Self { text: Some(Ok(file.text())), own: true, ..Self::new(named) }
    }

    /// What git's answer for it is told by: the file's path, or the commit's name.
    fn key(&self) -> &str {
        match &self.of {
            Shown::File(file) => &file.path,
            Shown::Commit(commit) => &commit.hash,
        }
    }

    /// Draws the diff over `view`. Returns whether it was closed.
    pub fn draw(&mut self, p: &mut Painter, ui: &mut Ui, view: Rect, actions: &mut Vec<Action>) -> bool {
        let t = p.theme;
        let (card, outside) = modal(p, ui, view, (1000.0, 800.0), "diff");
        let mut close = outside;
        if icon_button(p, ui, Rect::new(card.right() - 44.0, card.y + 14.0, 30.0, 30.0), icon::X, true) {
            close = true;
        }
        let mut right = card.right() - 58.0;
        if let Some(page) = &self.page {
            let at = Rect::new(card.right() - 78.0, card.y + 14.0, 30.0, 30.0);
            if icon_button(p, ui, at, icon::ARROW_OUT, true) {
                actions.push(Action::OpenLink(page.clone()));
            }
            ui.tip(id("diff-page"), at, || Tip::text("Open its page on the web".to_owned()));
            right = at.x - 14.0;
        }
        // A file leads with what happened to it, a commit with the first digits of its name.
        let (letter, title, changed) = match &self.of {
            Shown::File(file) => {
                let ink = change_ink(&t, file.change);
                let letter = p.label(file.change.letter(), theme::HEADING, card.x + 24.0, card.y + 19.0, ink);
                (letter, file.path.as_str(), (file.added, file.removed))
            }
            Shown::Commit(commit) => {
                let name = p.layout(commit.short(), MONO, None);
                let level = p.layout("0", theme::HEADING, None);
                p.text(&name, card.x + 24.0, name.top_beside(&level, card.y + 19.0), t.text_faint);
                (name.width() + 2.0, subject(commit), (commit.added, commit.removed))
            }
        };
        let mut path = p.layout(title, theme::HEADING, None);
        let left = counts(p, changed, right, (&path, card.y + 19.0));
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
            (self.git.all_unpushed, self.git.all_pushed, self.git.fetching) = (false, false, false);
        } else if self.git.loading && matches!(job, Job::Refresh) {
            // What is being read may be from before what just happened.
            self.git.again = true;
            return;
        }
        self.git.folder = folder;
        if matches!(job, Job::Fetch) {
            self.git.fetching = true;
        } else {
            (self.git.loading, self.git.again, self.git.stale) = (true, false, false);
            self.git.read_at = Some(Instant::now());
        }
        actions.push(Action::Git { folder: self.git.folder.clone(), job });
    }

    /// Reads the repository again, if the panel is there to show it.
    pub(super) fn refresh_git(&mut self, actions: &mut Vec<Action>) {
        // A lead works in no folder, and has none shown.
        if self.config.panel && !self.on_lead() {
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
        // About a pull request a card in a conversation names: for the sessions that work there.
        if let Report::Named { named, pull } = &report {
            let Some(found) = pull else { return };
            let there = |thread: &&mut Thread| thread.session.folder().as_os_str() == std::ffi::OsStr::new(folder);
            self.threads.values_mut().filter(there).for_each(|thread| thread.pull_found(named, found));
            return;
        }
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
            Report::Named { .. } => {}
            Report::Status { status, problem, fetched } => {
                self.git.status = status;
                if fetched {
                    self.git.fetching = false;
                } else {
                    self.git.loading = false;
                    self.git.took = self.git.read_at.map(|at| at.elapsed()).unwrap_or_default();
                }
                if let Some(problem) = problem {
                    self.notify(problem);
                }
            }
            Report::Diff { path, text } => {
                if let Some(Modal::Diff(view)) = &mut self.modal
                    && view.key() == path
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

    /// The user looks at what the context holds while a turn fills it: its engine is asked anew, once for
    /// each time it grew by a little, as it says so by itself only when the turn ends.
    fn ask_context_again(&mut self, actions: &mut Vec<Action>) {
        let Some(thread) = self.thread_mut().filter(|thread| thread.busy) else { return };
        let now = thread.session.context_tokens();
        if now.abs_diff(thread.context_asked) > 2_000.max(now / 50) {
            thread.context_asked = now;
            actions.push(Action::AskContext(thread.session.id.clone()));
        }
    }

    /// What the open session used, as rows of a name and a number. Resting
    /// the mouse on one opens what it is made of beside the panel: what the
    /// context holds, where the tokens went, which tools were called, which
    /// skills are loaded, what each model cost. Under a large context a
    /// line says how long the provider keeps it cached, with *Compact*
    /// beside it. Returns where they end, and whether that was clicked.
    fn draw_usage(&self, p: &mut Painter, ui: &mut Ui, (x, mut y, w): (f32, f32, f32)) -> (f32, bool) {
        let t = p.theme;
        let counted = self.thread().map(|thread| (thread, thread.total()));
        let Some((thread, total)) = counted.filter(|(_, total)| total.tokens() > 0) else {
            // A turn under way has used something, whatever its engine has said of it so far.
            let working = self.thread().is_some_and(|thread| thread.busy);
            let nothing = if working { "Nothing counted yet" } else { "Nothing used yet" };
            p.label(nothing, theme::SMALL, x, y, t.text_faint);
            return (y + 26.0, false);
        };
        let mut compacting = false;
        let context = thread.session.context_tokens();
        // How much the model takes: what its engine said, or what its provider lists.
        let listed = || {
            let agent = self.agent_in_use()?;
            let connection = self.connection(&agent)?;
            self.model_info(&connection.id, &agent.model).map(|model| model.context_window)
        };
        let window = if thread.session.window > 0 { thread.session.window } else { listed().unwrap_or(0) };
        let filled = if window > 0 { format!("{} of {}", compact(context), compact(window)) } else { compact(context) };

        let row = if window > 0 {
            // A ring that fills from its top, with how full it is in its middle.
            let full = ui.spring(id("context-full"), (context as f32 / window as f32).clamp(0.0, 1.0));
            let row = Rect::new(x - 8.0, y - 2.0, w + 16.0, 72.0);
            let hover = ui.anim(id("context-row"), f32::from(u8::from(ui.hovered(row))));
            p.rect(row, fade(t.hover, hover), theme::RADIUS_SM);
            let (center, ring) = ((x + 28.0, y + 34.0), (28.0, 6.0));
            p.arc(center, ring, (0.0, 1.0), 0.0, mix(t.hover, t.border_strong, 0.7));
            p.arc(center, ring, (0.0, full), 0.0, mix(t.mark, t.danger, ((full - 0.7) / 0.3).max(0.0)));
            let said = p.layout(&format!("{:.0}%", full * 100.0), theme::LABEL, None);
            p.text(&said, center.0 - said.width() * 0.5, center.1 - said.height() * 0.5, t.text);
            p.label(&filled, theme::HEADING, x + 72.0, y + 15.0, t.text);
            p.label("in context", theme::SMALL, x + 72.0, y + 35.0, t.text_muted);
            y += 80.0;
            row
        } else {
            let row = usage_row(p, ui, (x, y, w), ("Context", &filled), t.text);
            y += 24.0;
            row
        };
        ui.tip(id("context"), row, || context_tip(&context_now(&thread.session.context, context), window));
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
            let row = usage_row(p, ui, (x, y, w), (said.0, &said.1), t.text);
            ui.tip(id(said.0), row, || tokens_tip(&total));
            y += 24.0;
        }
        let row = usage_row(p, ui, (x, y, w), ("Tool calls", &total.tools.to_string()), t.text);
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
            let row = usage_row(p, ui, (x, y, w), ("Skills", ""), t.text);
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
            let row = usage_row(p, ui, (x, y, w), ("Cost", &money(total.cost)), t.text);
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
        let done = todos.iter().filter(|todo| todo.state == TodoState::Done).count();
        y = section(p, (x, y, w), "Tasks", &format!("{done} of {}", todos.len()));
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

    /// The session's subagents, when it has any: how each is doing and what it is for, those at work first
    /// and then those that ended, the newest first. A click opens one in the conversation's place, a click
    /// on the open one goes back. Only the first few until the rest is asked for. Returns where the list
    /// ends (`y` itself when there are none).
    fn draw_subagents(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, mut y, w): (f32, f32, f32),
        actions: &mut Vec<Action>,
    ) -> f32 {
        const ROW_H: f32 = 26.0;
        let t = p.theme;
        let Some(thread) = self.thread() else { return y };
        let all = thread.all_agents;
        let agents = thread.subagents(if all { usize::MAX } else { AGENTS_SHOWN });
        let stops = self.stops_tasks();
        if agents.count == 0 {
            return y;
        }
        y = section(p, (x, y, w), "Subagents", &format!("{} of {}", agents.count - agents.working, agents.count));
        let (sight, top) = (p.clip(), y);
        let mut pick = None;
        for (place, agent) in agents.rows.iter().enumerate() {
            // One that ended goes down to its place among those that did.
            let at = top + ui.glide(id(("subagent-slot", &agent.id)), place as f32 * ROW_H).round();
            let row = Rect::new(x - 8.0, at - 4.0, w + 16.0, ROW_H);
            if row.bottom() < sight.y || row.y > sight.bottom() {
                continue;
            }
            let hovered = ui.hovered(row);
            let hover =
                ui.anim(id(("subagent", &agent.id)), f32::from(u8::from((hovered && agent.opens) || agent.open)));
            p.rect(row, fade(t.hover, hover), theme::RADIUS_SM);
            let ink = mix(if agent.running { t.text } else { t.text_muted }, t.text, hover);
            agent_mark(p, ui, (x + 7.0, at + 9.0), (agent.running, agent.failed), ink);
            // One at work can be stopped on its own: the control shows on its row under the mouse.
            let stop =
                (stops && agent.running && hovered).then(|| Rect::new(row.right() - 26.0, row.y + 2.0, 22.0, 22.0));
            let mut label = p.layout(&agent.label, theme::SMALL, None);
            label.truncate(p.fonts, w - if stop.is_some() { 48.0 } else { 22.0 });
            p.text(&label, x + 22.0, at, ink);
            let stopping = stop.is_some_and(|stop| stop_control(p, ui, stop, id(("stop-subagent", &agent.id))));
            if stopping {
                self.stop_task(&agent.id, actions);
            } else if hovered && agent.opens && !stop.is_some_and(|stop| ui.hovered(stop)) {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(row) {
                    pick = Some((!agent.open).then(|| agent.id.to_string()));
                }
            }
        }
        y = top + agents.rows.len() as f32 * ROW_H;
        let mut turn = false;
        if agents.count > AGENTS_SHOWN {
            let words = if all { "Show fewer".to_owned() } else { format!("Show all {}", agents.count) };
            let width = p.layout(&words, theme::TINY, None).width();
            turn = link(p, ui, &words, (x + 22.0 + width, y + 1.0));
            y += 22.0;
        }
        if (turn || pick.is_some())
            && let Some(thread) = self.thread_mut()
        {
            // It shows with the next frame.
            thread.all_agents ^= turn;
            if let Some(pick) = pick {
                thread.open_agent(pick);
            }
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
        y = section(p, (x, y, w), "In the background", &tasks.len().to_string());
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
    pub(super) fn stop_task(&self, call: &str, actions: &mut Vec<Action>) {
        if let Some(thread) = self.thread() {
            actions.push(Action::StopTask { session: thread.session.id.clone(), call: call.to_owned() });
        }
    }

    /// The account whose plan limits the panel shows: the one the top bar
    /// names, which the open session thinks through and its next message
    /// goes to (whatever account it ran on before). `None` when that is an
    /// API provider.
    pub(super) fn limits_account(&self) -> Option<String> {
        let connection = self.provider_in_use()?;
        connection.kind.is_account().then_some(connection.id)
    }

    /// The provider the top bar names: the one the open session's next
    /// message goes to.
    pub(super) fn provider_in_use(&self) -> Option<Connection> {
        self.agent_in_use().and_then(|agent| self.connection(&agent))
    }

    /// Where the plan limits of the account the top bar names stand: a bar
    /// per window and when it starts over (and since when they stand, once
    /// that is a while), or a line saying when they are known. They are
    /// asked about by themselves now and then while the window has the
    /// user's attention, and at once with the refresh icon by them
    /// (`plan.rs`); a line under them says when the answer is no
    /// longer understood. Who is signed in to the account is not put on
    /// screen here. Returns where they end (`y` itself for an API provider).
    /// `provider` is the one the top bar names ([`Shell::provider_in_use`]).
    fn draw_limits(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, mut y, w): (f32, f32, f32),
        provider: Option<&Connection>,
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        // One whose tool tells nothing of them has nothing to wait for.
        let Some(provider) = provider.filter(|provider| Self::tells_limits(provider.kind)) else {
            self.limits_shown = None;
            return y;
        };
        let account = provider.id.as_str();
        if ui.focused {
            self.show_limits(provider, actions);
        }
        y += OVER;
        field_label(p, "Plan usage", x, y);
        let checking = self.checking(account);
        if self.can_check(provider)
            && icon_button(p, ui, Rect::new(x + w - 26.0, y - 6.0, 26.0, 26.0), icon::REFRESH, !checking)
        {
            self.check_limits(account, 0, true, actions);
        }
        y += 28.0;
        let known = self.limits.get(account).filter(|limits| !limits.windows.is_empty());
        if let Some(limits) = known {
            y = limit_bars(p, ui, limits, (x, y, w));
        }
        // Its tool does not answer as the app expects: said, with what it answered on the line's tooltip.
        let halted = self.check_halted(account);
        if let Some(plan::Halted { said, why }) = halted {
            let line = p.layout(said, theme::TINY, Some(w));
            p.text(&line, x, y, t.text_faint);
            ui.tip(id(("limits-changed", account)), Rect::new(x, y, w, line.height()), || Tip::text(why));
            y += line.height() + 8.0;
        }
        if let Some(limits) = known {
            if let Some(age) = limits_age(limits.at, atroxabot_core::unix_now()) {
                p.label(&age, theme::TINY, x, y, t.text_faint);
                y += 26.0;
            }
            return y;
        }
        let note = match provider.kind {
            _ if checking => "Checking…",
            // Its replies say nothing of them, and what helps is said already.
            ConnectionKind::Antigravity if halted.is_some() => return y,
            ConnectionKind::Antigravity if !self.can_check(provider) => "Known once it is signed in.",
            ConnectionKind::Antigravity => "Not known yet.",
            _ => "Known after this account's next reply.",
        };
        let note = p.layout(note, theme::SMALL, Some(w));
        p.text(&note, x, y, t.text_faint);
        y + note.height() + 8.0
    }

    /// Draws the panel in `rect`.
    pub(super) fn draw_panel(&mut self, p: &mut Painter, ui: &mut Ui, rect: Rect, actions: &mut Vec<Action>) {
        let t = p.theme;
        // Over the session, the boxes have a ground of their own: the window's.
        let rect = if self.panel_floats {
            let lifted = Rect::new(rect.x, rect.y + 6.0, rect.w, rect.h);
            let cover = (rect, theme::RADIUS_LG, t.panel);
            p.shadow_under(lifted, t.shadow, theme::RADIUS_LG, 28.0, cover);
            p.rect(rect, t.panel, theme::RADIUS_LG);
            rect.inset(theme::GAP)
        } else {
            rect
        };
        // Another session, another folder: its repository is read. A lead has no folder.
        let lead = self.on_lead();
        if !lead && (self.work_folder() != self.git.folder || self.git.due()) {
            self.refresh_git(actions);
        }
        // The whole panel scrolls as one when it is taller than the window.
        let view = rect;
        let offset = self.panel_scroll.update(ui, ui.hovered(rect));
        let clip = p.push_clip(view);
        // What scrolled out of sight is not under the mouse, wherever the mouse is.
        let mouse = ui.mouse;
        if !view.contains(mouse) {
            ui.mouse = (f32::MIN, f32::MIN);
        }
        let mut boxes = Boxes { top: rect.y - offset, x: rect.x, w: rect.w, next: 0.0 };
        let open = boxes.open(p, ui, "usage");
        let (x, y, w) = boxes.inside(open);
        field_label(p, if lead { "Lead" } else { "Session" }, x, y + OVER);
        let (used, compacting) = self.draw_usage(p, ui, (x, y + OVER + 28.0, w));
        boxes.close(p, ui, open, used);
        if ui.tells(id("context")) {
            self.ask_context_again(actions);
        }
        if compacting {
            self.send("/compact", false, Vec::new(), actions);
        }
        let open = boxes.open(p, ui, "tasks");
        let end = self.draw_todos(p, ui, boxes.inside(open));
        boxes.close(p, ui, open, end);
        let open = boxes.open(p, ui, "workers");
        let end = self.draw_workers(p, ui, boxes.inside(open), actions);
        boxes.close(p, ui, open, end);
        let open = boxes.open(p, ui, "subagents");
        let end = self.draw_subagents(p, ui, boxes.inside(open), actions);
        boxes.close(p, ui, open, end);
        let open = boxes.open(p, ui, "background");
        let end = self.draw_background(p, ui, boxes.inside(open), actions);
        boxes.close(p, ui, open, end);
        // Looked up once a frame: an account's plan limits, or what an API provider's account has left.
        let provider = self.provider_in_use();
        let open = boxes.open(p, ui, "limits");
        let end = self.draw_limits(p, ui, boxes.inside(open), provider.as_ref(), actions);
        boxes.close(p, ui, open, end);
        let open = boxes.open(p, ui, "balance");
        let end = self.draw_balance(p, ui, boxes.inside(open), provider.as_ref(), actions);
        boxes.close(p, ui, open, end);
        if !lead {
            let open = boxes.open(p, ui, "git");
            let end = self.draw_repository(p, ui, boxes.inside(open), actions);
            boxes.close(p, ui, open, end);
        }
        ui.mouse = mouse;
        let content = boxes.next - theme::GAP;
        self.panel_scroll.finish(ui, content, rect.h);
        if content > rect.h {
            // It fades out at its ends rather than being cut.
            if offset > 0.5 {
                p.gradient(Rect::new(view.x, view.y, view.w, 16.0), t.panel, fade(t.panel, 0.0), 0.0);
            }
            if offset < content - rect.h - 0.5 {
                p.gradient(Rect::new(view.x, view.bottom() - 16.0, view.w, 16.0), fade(t.panel, 0.0), t.panel, 0.0);
            }
        }
        p.set_clip(clip);
        self.panel_scroll.bar(p, ui, rect, content);
    }

    /// The repository of the folder the open session works in, under its heading, or why there is
    /// nothing to show of one. Returns where it ends.
    fn draw_repository(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, mut y, w): (f32, f32, f32),
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        y += OVER;
        field_label(p, "Git", x, y);
        let again = Rect::new(x + w - 26.0, y - 6.0, 26.0, 26.0);
        if icon_button(p, ui, again, icon::REFRESH, !self.git.fetching) {
            self.git.pulled_at = None;
            self.refresh_git(actions);
            // The remote is only asked here: it is the user's connection and sign-in.
            if self.git.status.as_ref().is_some_and(|status| status.remote) {
                self.git_job(Job::Fetch, actions);
            }
        }
        if let Some(status) = self.git.status.as_ref().filter(|status| status.remote) {
            ui.tip(id("git-again"), again, || heard_tip(status.heard, atroxabot_core::unix_now()));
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
        y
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
        // The branch, as a row that opens the list of them: no frame in the box.
        let branch = Rect::new(x - 8.0, y - 2.0, w + 16.0, 32.0);
        let (hovered, mid) = (ui.hovered(branch), branch.y + 16.0);
        let on = ui.anim(id("branch-row"), f32::from(u8::from(hovered || self.menu_open(Menu::Branch))));
        p.rect(branch, fade(t.hover, on), theme::RADIUS_SM);
        let (glyph, ink) = pull.as_ref().map_or((icon::BRANCH, t.text_muted), |pull| pull_mark(&t, pull.state));
        icon::draw(p, glyph, (x + 8.0, mid), 15.0, ink);
        let mut called = p.layout(&status.branch, theme::LABEL, None);
        let page = status.branch_page();
        called.truncate(p.fonts, w - if page.is_some() { 72.0 } else { 50.0 });
        p.text(&called, x + 24.0, mid - called.height() * 0.5, t.text);
        let chevron = (x + 24.0 + called.width() + 12.0, mid);
        icon::draw(p, icon::CHEVRON_DOWN, chevron, 13.0, mix(t.text_faint, t.text_muted, on));
        let to_page = page.is_some() && page_icon(p, ui, id("branch-page"), branch, 1.0);
        if hovered {
            ui.cursor = CursorIcon::Pointer;
            if let Some(page) = page.filter(|_| to_page) {
                actions.push(Action::OpenLink(page));
            } else if ui.clicked(branch) {
                self.toggle_menu(Menu::Branch, branch);
            }
        }
        y += 35.0;
        let mut sync = p.layout(&sync_line(status), theme::TINY, None);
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
            if status.files.is_empty() { "Changes".to_owned() } else { format!("Changes  {}", status.files.len()) };
        let changes = p.layout(&changes, theme::CAPTION, None);
        p.text(&changes, x, y, t.text_muted);
        let total = status.files.iter().fold((0, 0), |sum, file| (sum.0 + file.added, sum.1 + file.removed));
        counts(p, total, x + w, (&changes, y));
        y += 24.0;

        // The files, scrolling with the rest of the panel: only those in sight are drawn.
        if status.files.is_empty() {
            // What was committed is no change any more: it is listed under this.
            p.label(clean_line(status), theme::SMALL, x, y + 4.0, t.text_faint);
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
            // Its name, then faintly where it is: all of the row stands on the name's line.
            let (folder, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
            let mut name = p.layout(name, theme::SMALL, None);
            let top = mid - name.height() * 0.5;
            let left = counts(p, (file.added, file.removed), row.right() - 8.0, (&name, top));
            let room = left - row.x - 34.0;
            name.truncate(p.fonts, room);
            p.text(&name, row.x + 26.0, top, mix(t.text_muted, t.text, 0.5 + 0.5 * hover));
            let mut folder = p.layout(folder, theme::TINY, None);
            folder.truncate(p.fonts, room - name.width() - 8.0);
            p.text(&folder, row.x + 34.0 + name.width(), folder.top_beside(&name, top), t.text_faint);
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
        if !status.unpushed.is_empty() {
            y = self.draw_commits(p, ui, (x, y + 16.0, w), (status, true), actions);
        }
        if !status.pushed.is_empty() {
            y = self.draw_commits(p, ui, (x, y + 16.0, w), (status, false), actions);
        }
        if !status.elsewhere.is_empty() {
            y = self.draw_elsewhere(p, ui, (x, y + 16.0, w), &status.elsewhere);
        }
        y
    }

    /// The commits that wait to be pushed, or with `waiting` off those of the last day that wait no more:
    /// the newest first, more of one under the mouse and what it changed on a click. Only the newest few
    /// until the rest is asked for, so the list stays a glance. Returns where they end.
    fn draw_commits(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, mut y, w): (f32, f32, f32),
        (status, waiting): (&GitStatus, bool),
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        let commits = if waiting { &status.unpushed } else { &status.pushed };
        let count = if waiting { (status.ahead as usize).max(commits.len()) } else { commits.len() };
        let caption = match (waiting, status.remote) {
            (true, _) => "To push",
            (false, true) => "Pushed",
            (false, false) => "Committed",
        };
        let caption = p.layout(&format!("{caption}  {count}"), theme::CAPTION, None);
        p.text(&caption, x, y, t.text_muted);
        if !waiting {
            let since = p.layout("Last 24 hours", theme::TINY, None);
            p.text(&since, x + w - since.width(), since.top_beside(&caption, y), t.text_faint);
        } else if commits.len() == count {
            // What they come to, while every one of them was read.
            let sum = |sum: (u32, u32), commit: &Commit| {
                (sum.0.saturating_add(commit.added), sum.1.saturating_add(commit.removed))
            };
            counts(p, commits.iter().fold((0, 0), sum), x + w, (&caption, y));
        }
        y += 24.0;
        let all = if waiting { self.git.all_unpushed } else { self.git.all_pushed };
        let listed = if all { commits.len() } else { COMMITS_SHOWN.min(commits.len()) };
        let (sight, now) = (p.clip(), atroxabot_core::unix_now());
        let mut open = None;
        for commit in &commits[..listed] {
            let row = Rect::new(x - 8.0, y, w + 16.0, FILE_H - 2.0);
            y += FILE_H;
            if row.bottom() < sight.y || row.y > sight.bottom() {
                continue;
            }
            let hovered = ui.hovered(row);
            let hover = ui.anim(id(("commit", &commit.hash)), f32::from(u8::from(hovered)));
            p.rect(row, fade(t.hover, hover), theme::RADIUS_SM);
            let mid = row.y + row.h * 0.5;
            // One that waits is told from one that is safe by its icon, and stands out more.
            let (glyph, rest) = if waiting { (icon::COMMIT, 0.5) } else { (icon::CHECK, 0.0) };
            icon::draw(p, glyph, (row.x + 14.0, mid), 14.0, mix(t.text_faint, t.text_muted, hover));
            let mut said = p.layout(subject(commit), theme::SMALL, None);
            let top = mid - said.height() * 0.5;
            let page = status.commit_page(commit).filter(|_| !waiting);
            let mut to_page = false;
            let left = if waiting {
                counts(p, (commit.added, commit.removed), row.right() - 8.0, (&said, top))
            } else {
                // How long ago; under the mouse, the way to its page takes that place.
                let age = p.layout(&ago(now, commit.at), theme::TINY, None);
                let shown = if page.is_some() { (1.0 - 2.0 * hover).max(0.0) } else { 1.0 };
                let from = row.right() - 8.0 - age.width();
                p.text(&age, from, age.top_beside(&said, top), fade(t.text_faint, shown));
                if page.is_some() {
                    let key = id(("commit-page", &commit.hash));
                    to_page = page_icon(p, ui, key, row, (2.0 * hover - 1.0).max(0.0));
                }
                from.min(row.right() - 26.0) - 6.0
            };
            said.truncate(p.fonts, left - row.x - 34.0);
            p.text(&said, row.x + 26.0, top, mix(t.text_muted, t.text, rest + (1.0 - rest) * hover));
            // The way to its page says what it is itself.
            let about = Rect::new(row.x, row.y, row.w - if page.is_some() { 30.0 } else { 0.0 }, row.h);
            ui.tip(id(("commit-tip", &commit.hash)), about, || {
                let mut tip = commit_tip(commit, now);
                if self.config.streamer {
                    tip.rows.retain(|row| row.name != AUTHOR);
                }
                tip
            });
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if let Some(page) = page.filter(|_| to_page) {
                    actions.push(Action::OpenLink(page));
                } else if ui.clicked(row) {
                    open = Some(commit.clone());
                }
            }
        }
        if commits.len() > COMMITS_SHOWN {
            let words = if all { "Show fewer".to_owned() } else { format!("Show all {}", commits.len()) };
            let width = p.layout(&words, theme::TINY, None).width();
            if link(p, ui, &words, (x + 18.0 + width, y + 3.0)) {
                let all = if waiting { &mut self.git.all_unpushed } else { &mut self.git.all_pushed };
                *all = !*all;
                ui.animating = true;
            }
            y += 24.0;
        }
        // More wait than are read: the oldest are only counted.
        if listed == commits.len() && count > commits.len() {
            let older = format!("and {} older", count - commits.len());
            p.label(&older, theme::TINY, x + 18.0, y + 3.0, t.text_faint);
            y += 24.0;
        }
        if let Some(commit) = open {
            actions.push(Action::Git { folder: self.git.folder.clone(), job: Job::Show(commit.hash.clone()) });
            let page = status.commit_page(&commit);
            self.modal = Some(Modal::Diff(Box::new(DiffView::of_commit(commit, page))));
        }
        y
    }

    /// The other branches that hold commits no remote has: what would be forgotten there. A click opens the
    /// list of branches. Returns where they end.
    fn draw_elsewhere(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, mut y, w): (f32, f32, f32),
        branches: &[(String, u32)],
    ) -> f32 {
        let t = p.theme;
        p.label("On other branches", theme::CAPTION, x, y, t.text_muted);
        y += 24.0;
        for (name, count) in branches {
            let row = Rect::new(x - 8.0, y, w + 16.0, FILE_H - 2.0);
            y += FILE_H;
            let hovered = ui.hovered(row);
            let hover = ui.anim(id(("elsewhere", name)), f32::from(u8::from(hovered)));
            p.rect(row, fade(t.hover, hover), theme::RADIUS_SM);
            let mid = row.y + row.h * 0.5;
            icon::draw(p, icon::BRANCH, (row.x + 14.0, mid), 14.0, mix(t.text_faint, t.text_muted, hover));
            let mut called = p.layout(name, theme::SMALL, None);
            let top = mid - called.height() * 0.5;
            let waits = p.layout(&format!("{count} to push"), theme::TINY, None);
            let left = row.right() - 8.0 - waits.width();
            p.text(&waits, left, waits.top_beside(&called, top), t.text_faint);
            called.truncate(p.fonts, left - row.x - 34.0);
            p.text(&called, row.x + 26.0, top, mix(t.text_muted, t.text, 0.5 + 0.5 * hover));
            if hovered {
                ui.cursor = CursorIcon::Pointer;
                if ui.clicked(row) {
                    self.toggle_menu(Menu::Branch, row);
                }
            }
        }
        y
    }
}

/// The way to the page on the web of what `row` is about, at its right end, `shown` that far. Returns whether it
/// was clicked.
fn page_icon(p: &mut Painter, ui: &mut Ui, key: u64, row: Rect, shown: f32) -> bool {
    let t = p.theme;
    let area = Rect::new(row.right() - 30.0, row.y, 30.0, row.h);
    let hovered = ui.hovered(area);
    let hover = ui.anim(key, f32::from(u8::from(hovered)));
    ui.tip(key, area, || Tip::text("Open on the web".to_owned()));
    icon::draw(
        p,
        icon::ARROW_OUT,
        (row.right() - 15.0, row.y + row.h * 0.5),
        14.0,
        fade(mix(t.text_faint, t.text, hover), shown),
    );
    hovered && ui.clicked(area)
}

/// How the branch stands against its remote, in a line.
fn sync_line(status: &GitStatus) -> String {
    if !status.remote {
        return "Only on this computer".to_owned();
    }
    let remote = status.upstream.split('/').next().unwrap_or_default();
    match (status.gone, status.upstream.is_empty(), status.ahead, status.behind) {
        (true, _, 0, _) => format!("Deleted on {remote}, nothing left to push"),
        (true, _, ahead, _) => format!("Deleted on {remote} · {ahead} to push"),
        (_, true, 0, _) => "Nothing of its own to push yet".to_owned(),
        (_, true, ..) => "Not pushed anywhere yet".to_owned(),
        (.., 0, 0) => format!("Up to date with {}", status.upstream),
        (.., ahead, 0) => format!("{ahead} to push to {}", status.upstream),
        (.., 0, behind) => format!("{behind} to pull from {}", status.upstream),
        (.., ahead, behind) => format!("{ahead} to push · {behind} to pull"),
    }
}

/// What stands under the changes when there are none: where the work went.
fn clean_line(status: &GitStatus) -> &'static str {
    if status.ahead > 0 {
        "Everything is committed"
    } else if status.pushed.is_empty() {
        "Nothing changed"
    } else if status.remote {
        "Everything is committed and pushed"
    } else {
        "Everything is committed"
    }
}

/// Whether the tool called `name` may have changed the repository: it edits, runs something, or is not known.
fn may_change(name: &str) -> bool {
    matches!(tool_icon(name), icon::TERMINAL | icon::PEN | icon::WRENCH)
}

/// What the refresh button does, and how old what git knows of the remote is.
fn heard_tip(heard: u64, now: u64) -> Tip {
    let when = match ago(now, heard).as_str() {
        _ if heard == 0 => "not yet".to_owned(),
        "now" => "just now".to_owned(),
        past => format!("{past} ago"),
    };
    Tip::text(format!("Ask the remote what is new. Last heard: {when}."))
}

/// The first line of a commit's message, or what stands in for one left empty.
fn subject(commit: &Commit) -> &str {
    if commit.subject.is_empty() { "No message" } else { &commit.subject }
}

/// What a commit's card calls who wrote it.
const AUTHOR: &str = "Author";

/// A commit as a card: the first line of its message in full, who wrote it, when, and how much
/// it changed.
fn commit_tip(commit: &Commit, now: u64) -> Tip {
    let when = match ago(now, commit.at).as_str() {
        "now" => "just now".to_owned(),
        past => format!("{past} ago"),
    };
    let mut tip = Tip::card(format!("Commit {}", commit.short()), when);
    subject(commit).clone_into(&mut tip.text);
    tip.rows.push(Row::new(AUTHOR, commit.author.as_str()));
    // A merge lists no files of its own, and a picture has no lines.
    if commit.files > 0 {
        tip.rows.push(Row::new("Files", commit.files.to_string()));
    }
    let lines = [(commit.added, '+'), (commit.removed, '−')]
        .map(|(count, sign)| if count > 0 { format!("{sign}{count}") } else { String::new() });
    if lines.iter().any(|part| !part.is_empty()) {
        tip.rows.push(Row::new("Lines", lines.join(" ").trim()));
    }
    tip
}

/// The icon of a branch on a pull request that stands at `state`, and its ink:
/// green while open, as a diff's added lines, purple once merged, red once
/// closed unmerged.
pub(super) fn pull_mark(t: &Palette, state: PullState) -> (char, Color) {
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

/// `parts`, what the context held when its engine last said so, brought to the `now` tokens it holds: that is
/// said at the end of a turn, and the turn under way has added to it since. What grows is the conversation.
fn context_now(parts: &[ContextPart], now: u64) -> Vec<ContextPart> {
    let mut parts = parts.to_vec();
    let others = |part: &&ContextPart| !part.reserved && part.name != "Messages";
    let others: u64 = parts.iter().filter(others).map(|part| part.tokens).sum();
    let Some(messages) = parts.iter_mut().find(|part| part.name == "Messages").filter(|_| now > others) else {
        return parts;
    };
    let then = std::mem::replace(&mut messages.tokens, now - others);
    if messages.tokens < then {
        // Summarised since: what it was made of is gone.
        messages.parts.clear();
    } else if messages.tokens - then > then / 20 {
        messages.parts.push(ContextPart::new("This turn so far", messages.tokens - then));
    }
    parts
}

/// What the context holds, as a card: a ring that stands for a `window` of that many tokens (0
/// when unknown: then for what is held) and fills from its top, with how full it is in its
/// middle; under it each kind with its tokens and its share, what the larger ones are made of,
/// the room kept for summarising (hollow, at the ring's end) and what is free (the bare track).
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
    let (middle, sum) = if window > 0 {
        (share(used, window), format!("{} window", compact(window)))
    } else {
        (compact(used), "Window not known".to_owned())
    };
    // Beside the ring: how much more fits before the agent summarises to make room.
    let mut beside = vec![("In use".to_owned(), compact(used))];
    if window > 0 {
        beside.push(("Room left".to_owned(), compact(whole - used - reserved)));
    }
    let figure = Figure::Ring { parts: ring_parts(&figure, reserved, whole), middle, beside };
    Tip { figure, rows, ..Tip::card("Context", sum) }
}

/// Where the session's tokens went, as a card: one bar in four parts, as the statistics draw a
/// period's, and each part with its tokens and its share.
fn tokens_tip(total: &Tally) -> Tip {
    let parts = token_parts(total);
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
    Tip::text(if detail.is_empty() { todo.subject.clone() } else { format!("{}\n\n{detail}", todo.subject) })
}

#[cfg(test)]
mod tests {
    use atroxabot_core::{Agent, Config};

    use super::*;

    #[test]
    fn tooltips_say_what_a_row_cuts_short() {
        let todo = Todo { subject: "Fix it".into(), detail: " In the parser ".into(), ..Todo::default() };
        assert_eq!(todo_tip(&todo).text, "Fix it\n\nIn the parser");
        assert_eq!(todo_tip(&Todo { subject: "Fix it".into(), ..Todo::default() }).text, "Fix it");
    }

    #[test]
    fn only_an_account_that_tells_its_limits_has_a_place_for_them() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let fonts = crate::text::Fonts::load();
        let (mut atlas, mut images) = (crate::text::GlyphAtlas::default(), crate::image::ImageAtlas::default());
        let view = Rect::new(0.0, 0.0, 400.0, 400.0);
        let mut ui = Ui::default();
        let mut tall = |kind: ConnectionKind| {
            let account = Connection { id: "one".into(), kind, ..Connection::default() };
            let mut instances = Vec::new();
            let palette = theme::Scheme::Black.palette();
            let mut p = Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, palette);
            shell.draw_limits(&mut p, &mut ui, (0.0, 0.0, 300.0), Some(&account), &mut Vec::new())
        };
        for telling in [ConnectionKind::ClaudeAgent, ConnectionKind::Codex, ConnectionKind::Antigravity] {
            assert!(tall(telling) > 0.0, "{telling:?} tells them");
        }
        for silent in [ConnectionKind::Grok, ConnectionKind::ClaudeApi] {
            assert!(tall(silent).abs() < f32::EPSILON, "{silent:?} never tells any");
        }
    }

    #[test]
    fn a_mark_on_a_limits_bar_says_where_the_time_is() {
        let hour = 3_600;
        let lengths = ["five_hour", "seven_day", "seven_day_opus", "300_minute", "7_day", "1_week"].map(window_length);
        assert_eq!(
            lengths.map(Option::unwrap_or_default),
            [5 * hour, 168 * hour, 168 * hour, 5 * hour, 168 * hour, 168 * hour]
        );
        for unknown in ["long_window", "short_window", "", "five", "0_hour", "seven_moons", "99999999999999999999_day"]
        {
            assert_eq!(window_length(unknown), None, "{unknown}");
        }
        let window =
            |name: &str, resets: u64| LimitWindow { name: name.into(), used: 0.5, resets, label: String::new() };
        let now = 1_000_000;
        // Two of five hours have passed.
        let (share, length) = passed(&window("five_hour", now + 3 * hour), now).unwrap();
        assert!((share - 0.4).abs() < 1e-4 && length == 5 * hour);
        // It does not say when it starts over, has started over, or would start over later than it lasts.
        for resets in [0, now, now - 60, now + 6 * hour] {
            assert_eq!(passed(&window("five_hour", resets), now), None, "{resets}");
        }
        assert_eq!(passed(&window("long_window", now + hour), now), None);

        // Half used with two fifths of the time gone: the other half goes in two more hours, an hour short.
        let fast = pace_line((0.4, 5 * hour), 0.5);
        assert_eq!(fast, "40% of the time has passed, 50% is used. At this pace the limit is reached in 2h 0m.");
        let slow = pace_line((0.4, 5 * hour), 0.3);
        assert_eq!(slow, "40% of the time has passed, 30% is used. At this pace it lasts until it starts over.");
        // Too early to say, or nothing used: only where things stand.
        assert_eq!(pace_line((0.01, 5 * hour), 0.2), "1% of the time has passed, 20% is used.");
        assert_eq!(pace_line((0.5, 5 * hour), 0.0), "50% of the time has passed, 0% is used.");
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
        assert_eq!((tip.title.as_str(), tip.sum.as_str(), tip.beside), ("Context", "200.0k window", true));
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
        // The largest is drawn the strongest; each row wears what stands for it in the ring.
        let marks: Vec<_> = tip.rows.iter().filter_map(|row| row.mark).collect();
        let (strong, mid, faint) = (Mark::Held(SHADES[0]), Mark::Held(SHADES[1]), Mark::Held(SHADES[2]));
        assert_eq!(marks, [mid, faint, strong, Mark::Reserved, Mark::Free]);
        let Figure::Ring { parts: ring, middle, beside } = &tip.figure else { panic!("no ring") };
        let drawn: Vec<Mark> = ring.iter().map(|(_, mark)| *mark).collect();
        assert_eq!(drawn, [mid, faint, strong, Mark::Free, Mark::Reserved], "what is kept free ends the ring");
        let near = |share: f32, wanted: f32| (share - wanted).abs() < 1e-4;
        assert!(near(ring[0].0, 0.02) && near(ring[1].0, LEAST_SHARE), "what holds anything shows: {ring:?}");
        assert!(near(ring[2].0, 0.04) && near(ring[4].0, 0.05), "{ring:?}");
        assert!(near(ring.iter().map(|(share, _)| share).sum(), 1.0), "the ring closes: {ring:?}");
        let beside: Vec<_> = beside.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect();
        assert_eq!((middle.as_str(), beside), ("6%", vec![("In use", "12.4k"), ("Room left", "177.6k")]));

        // No window known: the ring is of what is held, and nothing is free.
        let tip = context_tip(&parts[..3], 0);
        assert_eq!(tip.sum, "Window not known");
        assert!(tip.rows.iter().all(|row| row.name != "Free space"), "no window, no free space");
        let Figure::Ring { parts: ring, middle, .. } = &tip.figure else { panic!("no ring") };
        assert!(ring.iter().all(|(_, mark)| matches!(mark, Mark::Held(_))) && middle == "12.4k");
        let unknown = context_tip(&[], 200_000);
        assert!(unknown.rows.is_empty() && !unknown.text.is_empty(), "not known yet: a line says when it will be");

        // A ring never has more than a turn, however many slivers it is of; a context over its window is full.
        let many: Vec<(u64, Mark)> = (0..150).map(|_| (10, Mark::Held(1.0))).collect();
        let turn = |parts: &[(f32, Mark)]| parts.iter().map(|(share, _)| share).sum::<f32>();
        assert!(near(turn(&ring_parts(&many, 600, 1_500)), 1.0));
        let over = ring_parts(&[(900, mid), (300, strong)], 100, 1_000);
        assert!(near(turn(&over), 1.0) && over.iter().all(|(share, _)| *share > 0.0), "{over:?}");
        assert_eq!(ring_parts(&[], 0, 0), [(1.0, Mark::Free)]);
        assert_eq!(
            (share(0, 10), share(1, 1_000), share(1, 3), share(5, 0)),
            ("0%".into(), "<1%".into(), "33%".into(), "500%".into())
        );
        assert_eq!(shades(&[5, 9, 9, 1]), [SHADES[2], SHADES[0], SHADES[1], SHADES[3]]);
    }

    #[test]
    fn the_context_card_says_what_the_row_says_while_a_turn_goes_on() {
        let inner = vec![ContextPart::new("Attachments", 8_000)];
        let parts = [
            ContextPart::new("System tools", 20_000),
            ContextPart { parts: inner, ..ContextPart::new("Messages", 10_000) },
            ContextPart { reserved: true, ..ContextPart::new("Autocompact buffer", 33_000) },
        ];
        let tip = context_tip(&context_now(&parts, 326_300), 1_000_000);
        let Figure::Ring { middle, beside, .. } = &tip.figure else { panic!("no ring") };
        assert_eq!((middle.as_str(), beside[0].1.as_str()), ("33%", "326.3k"), "a long turn after a short one");
        assert!(rows(&tip).contains(&("Messages", "306.3k · 31%", false)));
        assert!(rows(&tip).contains(&("This turn so far", "296.3k", true)));
        // Counted a little differently, there is nothing to tell; summarised, the old parts are gone.
        assert_eq!(context_now(&parts, 30_100)[1].parts.len(), 1);
        assert!(context_now(&parts, 22_000)[1].parts.is_empty());
        // Looked at during the turn, its engine is asked for the rest, and not again at every frame.
        let agent = atroxabot_core::Agent::new("Scout");
        let mut shell = Shell::new(atroxabot_core::Config::default(), vec![agent], Vec::new());
        let mut actions = Vec::new();
        shell.send("Hello", false, Vec::new(), &mut actions);
        shell.thread_mut().unwrap().session.spending.context.input_tokens = 326_300;
        actions.clear();
        shell.ask_context_again(&mut actions);
        shell.ask_context_again(&mut actions);
        assert!(matches!(&actions[..], [Action::AskContext(_)]), "{}", actions.len());
        // Nothing counted, or nothing known: as it was.
        assert_eq!(context_now(&parts, 0), parts);
        assert!(context_now(&[], 5_000).is_empty());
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
        assert_eq!(shown("five_hour_gemini", "Gemini"), "5-hour, Gemini");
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
        let report =
            |status: &GitStatus| Report::Status { status: Some(status.clone()), problem: None, fetched: false };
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
    fn a_commit_that_waits_to_be_pushed_opens_into_what_it_is() {
        let commit = |subject: &str, files, added, removed| Commit {
            hash: "9b04e17c0ffee".repeat(4)[..40].to_owned(),
            subject: subject.into(),
            author: "Ada".into(),
            at: 50_000,
            files,
            added,
            removed,
        };
        let tip = commit_tip(&commit("Add forks", 2, 12, 0), 50_000 + 2 * 3600);
        assert_eq!(
            (tip.title.as_str(), tip.sum.as_str(), tip.text.as_str()),
            ("Commit 9b04e17", "2h ago", "Add forks")
        );
        assert_eq!(rows(&tip), [("Author", "Ada", false), ("Files", "2", false), ("Lines", "+12", false)]);
        assert_eq!(rows(&commit_tip(&commit("x", 1, 3, 4), 0))[2].1, "+3 −4");
        // A merge lists no files, and a message may be empty.
        let merge = commit_tip(&commit("", 0, 0, 0), 50_000);
        assert_eq!((merge.sum.as_str(), merge.text.as_str()), ("just now", "No message"));
        assert_eq!(rows(&merge), [("Author", "Ada", false)]);
    }

    #[test]
    fn a_click_on_a_commit_shows_what_it_changed() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.pending_folder = "/work".into();
        shell.toggle_panel(&mut actions);
        let commit = |index: usize| Commit {
            hash: format!("{index:040x}"),
            subject: format!("Commit {index}"),
            files: 1,
            added: 1,
            ..Commit::default()
        };
        let status = GitStatus {
            branch: "main".into(),
            upstream: "origin/main".into(),
            ahead: 7,
            unpushed: (1..=7).map(commit).collect(),
            ..GitStatus::default()
        };
        shell.git_report("/work", Report::Status { status: Some(status), problem: None, fetched: false });

        // The mouse is let go on the panel, from its foot up, until a click lands on a commit:
        // the list is the last thing in it, and shows the newest few.
        let fonts = crate::text::Fonts::load();
        let (mut atlas, mut images) = (crate::text::GlyphAtlas::default(), crate::image::ImageAtlas::default());
        let (view, mut ui) = (Rect::new(0.0, 0.0, 1440.0, 900.0), Ui::default());
        let mut frame = |shell: &mut Shell, at: Option<(f32, f32)>| {
            let (mut instances, mut asked) = (Vec::new(), Vec::new());
            ui.begin(0.016, 1.0);
            ui.focused = true;
            if let Some(at) = at {
                (ui.mouse, ui.press_pos, ui.released) = (at, at, true);
            }
            let palette = crate::theme::Scheme::Black.palette();
            let mut p = Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, palette);
            shell.draw(&mut p, &mut ui, view, crate::theme::Scheme::Black, &mut asked);
            ui.end();
            asked
        };
        frame(&mut shell, None);
        let mut asked = Vec::new();
        for y in (300..880).rev().step_by(6) {
            asked = frame(&mut shell, Some((1300.0, y as f32)));
            if shell.modal.is_some() {
                break;
            }
        }
        let shown = |action: &Action| match action {
            Action::Git { folder, job: Job::Show(hash) } if folder == "/work" => Some(hash.clone()),
            _ => None,
        };
        let hash = asked.iter().find_map(shown).expect("git is asked what the commit changed");
        assert_eq!(hash, format!("{:040x}", 5), "the last of the few that are listed");
        let reading = |shell: &Shell| match &shell.modal {
            Some(Modal::Diff(view)) => view.text.clone(),
            _ => panic!("the commit is open"),
        };
        assert_eq!(reading(&shell), None, "still being read");
        // Git's answer about another commit, or about a file, is not this one's.
        shell.git_report("/work", Report::Diff { path: format!("{:040x}", 4), text: Ok("other".into()) });
        assert_eq!(reading(&shell), None);
        shell.git_report("/work", Report::Diff { path: hash, text: Ok("diff --git".into()) });
        assert_eq!(reading(&shell), Some(Ok("diff --git".into())));
    }

    #[test]
    fn the_line_under_the_branch_says_where_its_work_is() {
        let status = |upstream: &str, gone, ahead, behind| GitStatus {
            upstream: upstream.into(),
            remote: true,
            gone,
            ahead,
            behind,
            ..GitStatus::default()
        };
        for (upstream, gone, ahead, behind, line) in [
            ("", false, 0, 0, "Nothing of its own to push yet"),
            ("", false, 2, 0, "Not pushed anywhere yet"),
            ("origin/fix", false, 0, 0, "Up to date with origin/fix"),
            ("origin/fix", false, 2, 0, "2 to push to origin/fix"),
            ("origin/fix", false, 0, 3, "3 to pull from origin/fix"),
            ("origin/fix", false, 2, 3, "2 to push · 3 to pull"),
            // Merged and deleted there: what came after is never called up to date.
            ("origin/fix", true, 1, 0, "Deleted on origin · 1 to push"),
            ("origin/fix", true, 0, 0, "Deleted on origin, nothing left to push"),
        ] {
            assert_eq!(sync_line(&status(upstream, gone, ahead, behind)), line);
        }
        let alone = GitStatus { pushed: vec![Commit::default()], ..GitStatus::default() };
        assert_eq!(
            (sync_line(&alone).as_str(), clean_line(&alone)),
            ("Only on this computer", "Everything is committed")
        );
        let pushed = GitStatus { remote: true, ..alone };
        assert_eq!(clean_line(&pushed), "Everything is committed and pushed");
        assert_eq!(clean_line(&GitStatus { ahead: 1, ..pushed }), "Everything is committed");
        assert_eq!(clean_line(&status("origin/fix", false, 0, 0)), "Nothing changed");
    }

    #[test]
    fn the_panel_looks_again_while_the_agent_works() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.pending_folder = "/work".into();
        shell.toggle_panel(&mut actions);
        let reads =
            |actions: &[Action]| actions.iter().filter(|a| matches!(a, Action::Git { job: Job::Refresh, .. })).count();
        let report = |fetched| Report::Status { status: Some(GitStatus::default()), problem: None, fetched };
        // Something happens while it is read: one read is out at a time, and one more follows it.
        shell.refresh_git(&mut actions);
        shell.refresh_git(&mut actions);
        assert_eq!((reads(&actions), shell.git.due()), (1, false));
        // The remote's answer is not the one that is waited for.
        shell.git_report("/work", report(true));
        assert!(!shell.git.due());
        shell.git_report("/work", report(false));
        assert!(shell.git.due());
        shell.refresh_git(&mut actions);
        shell.git_report("/work", report(false));
        assert_eq!((reads(&actions), shell.git.due()), (2, false));

        // What only reads changes nothing; a command may have, and is followed once git had its rest.
        shell.git.tool_ran("Read");
        shell.git.tool_ran("Grep");
        assert!(!shell.git.stale);
        shell.git.tool_ran("Bash");
        assert!(shell.git.stale && !shell.git.due(), "it was read this moment");
        shell.git.read_at = Instant::now().checked_sub(Duration::from_secs(3));
        assert!(shell.git.due());
        shell.git.took = Duration::from_secs(2);
        assert!(!shell.git.due(), "a repository that takes long is left alone longer");
        for name in ["Edit", "apply_patch_command", "mcp__git__commit"] {
            assert!(may_change(name), "{name}");
        }
    }

    #[test]
    fn a_pushed_commit_and_the_branch_open_their_pages() {
        let mut shell = Shell::new(Config::default(), vec![Agent::new("Scout")], Vec::new());
        shell.pending_folder = "/work".into();
        shell.toggle_panel(&mut Vec::new());
        let status = GitStatus {
            branch: "fix".into(),
            upstream: "origin/fix".into(),
            remote: true,
            pushed: vec![Commit { hash: "ab".repeat(20), subject: "Fix it".into(), ..Commit::default() }],
            web: atroxabot_core::git::Web::of("git@github.com:me/parser.git"),
            ..GitStatus::default()
        };
        shell.git_report("/work", Report::Status { status: Some(status), problem: None, fetched: false });
        let fonts = crate::text::Fonts::load();
        let (mut atlas, mut images) = (crate::text::GlyphAtlas::default(), crate::image::ImageAtlas::default());
        let (view, mut ui) = (Rect::new(0.0, 0.0, 1440.0, 900.0), Ui::default());
        let mut pages = Vec::new();
        // The mouse comes down the right edge of the box, where the ways to the web are, and clicks all along.
        for y in (0..900).step_by(8) {
            let mut instances = Vec::new();
            let mut asked = Vec::new();
            ui.begin(0.016, 1.0);
            ui.focused = true;
            let at = (view.right() - theme::GAP - 16.0 - 8.0, y as f32);
            (ui.mouse, ui.press_pos, ui.released) = (at, at, true);
            let palette = crate::theme::Scheme::Black.palette();
            let mut p = Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, palette);
            shell.draw(&mut p, &mut ui, view, crate::theme::Scheme::Black, &mut asked);
            ui.end();
            assert!(shell.modal.is_none() && shell.menu.is_none(), "the row under it is not clicked too, at {y}");
            pages.extend(
                asked.into_iter().filter_map(|a| if let Action::OpenLink(page) = a { Some(page) } else { None }),
            );
        }
        pages.dedup();
        let page = |rest: &str| format!("https://github.com/me/parser/{rest}");
        assert_eq!(pages, [page("tree/fix"), page(&format!("commit/{}", "ab".repeat(20)))]);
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
        shell.git_report("/work", Report::Status { status: Some(status), problem: None, fetched: false });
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
