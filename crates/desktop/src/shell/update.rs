//! Updating the app (at the top of the settings' General page): the version
//! that runs, and a button that looks for a newer one.
//!
//! Every step is the user's click: looking, downloading, restarting. The
//! app never looks for a release by itself, and a version that was
//! downloaded waits until the user restarts into it. What a release must
//! be to be taken is `atroxabot_core::update`'s.

#![expect(clippy::many_single_char_names, reason = "p, t, x, y and w are the drawing code's names everywhere")]

use atroxabot_core::update::{DOWNLOADS, Job, Release, Report, Staged};

use super::Shell;
use super::group::{Group, PAD, at_right, button_width, note};
use crate::app::Action;
use crate::logo::Logo;
use crate::paint::{Painter, Rect, fade};
use crate::theme;
use crate::ui::{ButtonStyle, Ui, button};

/// How far updating has come since the app started.
#[derive(Debug, Default)]
pub(super) enum Updater {
    /// Nobody asked yet.
    #[default]
    Idle,
    /// Looking for a newer version.
    Checking,
    /// Looked: this is the newest.
    Newest,
    /// A newer version is out.
    Available(Release),
    /// It is being downloaded.
    Downloading {
        /// The version.
        release: Release,
        /// Bytes so far.
        done: u64,
        /// Bytes in all.
        size: u64,
    },
    /// It is downloaded and checked: a restart away.
    Ready(Staged),
    /// It is in place, and the app is closing to start it.
    Restarting,
    /// Something went wrong; why.
    Failed(String),
}

impl Updater {
    /// Takes in what a job came to, or how far a download is.
    fn report(&mut self, report: Report) {
        *self = match (std::mem::take(self), report) {
            (_, Report::Checked(Ok(Some(release)))) => Self::Available(release),
            (_, Report::Checked(Ok(None))) => Self::Newest,
            (Self::Downloading { release, .. }, Report::Progress { done, size }) => {
                Self::Downloading { release, done, size }
            }
            (_, Report::Downloaded(Ok(staged))) => Self::Ready(staged),
            (_, Report::Checked(Err(why)) | Report::Downloaded(Err(why))) => Self::Failed(why),
            // Progress of a download nobody waits for any more.
            (state, Report::Progress { .. }) => state,
        };
    }

    /// The line under the app's name.
    fn detail(&self) -> String {
        const MINE: &str = concat!("Version ", env!("CARGO_PKG_VERSION"));
        match self {
            Self::Idle => MINE.into(),
            Self::Checking => format!("{MINE}. Looking for a newer one…"),
            Self::Newest => format!("{MINE} is the newest."),
            Self::Available(release) => {
                format!("Version {} is out. You have {}.", release.version, env!("CARGO_PKG_VERSION"))
            }
            Self::Downloading { release, done, size } => {
                format!("Downloading version {}: {}%", release.version, done * 100 / (*size).max(1))
            }
            Self::Ready(staged) => format!("Version {} is ready: restart to use it.", staged.version),
            Self::Restarting => "Restarting…".into(),
            Self::Failed(_) => "The update did not work.".into(),
        }
    }
}

impl Shell {
    /// What an update job came to.
    pub fn update_report(&mut self, report: Report) {
        self.updater.report(report);
    }

    /// The new version could not be moved in: nothing changed.
    pub fn update_failed(&mut self, why: String) {
        self.updater = Updater::Failed(why);
    }
}

/// The app's own sheet in the settings: its mark, its version, and the button that updates it. Returns where
/// it ends.
pub(super) fn draw(
    p: &mut Painter,
    ui: &mut Ui,
    (x, y, w): (f32, f32, f32),
    shell: &mut Shell,
    actions: &mut Vec<Action>,
) -> f32 {
    let t = p.theme;
    let mut group = Group::open(p, "app", (x, y, w));
    let row = group.space(p, 80.0, PAD);
    let mid = row.y + row.h * 0.5;
    // The app's mark, as on its icon.
    let tile = Rect::new(row.x + PAD, mid - 22.0, 44.0, 44.0);
    p.rect(tile, t.text, 11.0);
    p.logo(Logo::App, (tile.x + 22.0, tile.y + 22.0), 26.0, t.bg);
    p.label("AtroxaBot", theme::HEADING, tile.right() + 14.0, mid - 20.0, t.text);
    p.label(&shell.updater.detail(), theme::ROW_NOTE, tile.right() + 14.0, mid + 2.0, t.text_muted);
    let act = |p: &mut Painter, ui: &mut Ui, label: &str, style: ButtonStyle, enabled: bool| {
        let at = at_right(row, button_width(p, label), 0.0);
        button(p, ui, at, label, style, enabled)
    };
    let mut next = None;
    match &shell.updater {
        Updater::Idle | Updater::Newest | Updater::Checking => {
            let idle = !matches!(shell.updater, Updater::Checking);
            if act(p, ui, "Check for updates", ButtonStyle::Soft, idle) {
                actions.push(Action::Update(Job::Check));
                next = Some(Updater::Checking);
            }
        }
        Updater::Available(release) => {
            if act(p, ui, "Update", ButtonStyle::Primary, true) {
                actions.push(Action::Update(Job::Download(release.clone())));
                next = Some(Updater::Downloading { release: release.clone(), done: 0, size: 1 });
            }
        }
        Updater::Downloading { done, size, .. } => {
            let track = Rect::new(row.right() - PAD - 160.0, mid - 3.0, 160.0, 6.0);
            p.rect(track, fade(t.text, 0.1), 3.0);
            let part = (*done as f32 / (*size).max(1) as f32).clamp(0.0, 1.0);
            p.rect(Rect::new(track.x, track.y, (track.w * part).max(6.0), track.h), t.accent, 3.0);
        }
        Updater::Ready(staged) => {
            if act(p, ui, "Restart to update", ButtonStyle::Primary, true) {
                actions.push(Action::InstallUpdate(staged.clone()));
                next = Some(Updater::Restarting);
            }
        }
        Updater::Restarting => {}
        Updater::Failed(_) => {
            if act(p, ui, "Try again", ButtonStyle::Soft, true) {
                actions.push(Action::Update(Job::Check));
                next = Some(Updater::Checking);
            }
            let label = "Download page";
            let page = at_right(row, button_width(p, label), button_width(p, "Try again") + 6.0);
            if button(p, ui, page, label, ButtonStyle::Ghost, true) {
                actions.push(Action::OpenLink(DOWNLOADS.into()));
            }
        }
    }
    let mut y = group.close(p, ui);
    // Under it, in full: why it failed, or what a restart costs.
    let under = match &shell.updater {
        Updater::Failed(why) => Some(why.as_str()),
        Updater::Ready(_) if shell.is_busy() => Some("An agent is working: restarting stops it."),
        _ => None,
    };
    if let Some(text) = under {
        y = note(p, (x, y + 10.0, w), text);
    }
    if let Some(next) = next {
        shell.updater = next;
    }
    y
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_move_the_update_along() {
        let mut updater = Updater::Checking;
        updater.report(Report::Checked(Ok(None)));
        assert!(matches!(updater, Updater::Newest));
        assert!(updater.detail().ends_with("is the newest."));
        // Progress with no download running changes nothing.
        updater.report(Report::Progress { done: 1, size: 2 });
        assert!(matches!(updater, Updater::Newest));
        updater.report(Report::Checked(Err("offline".into())));
        assert!(matches!(&updater, Updater::Failed(why) if why == "offline"));
        updater.report(Report::Downloaded(Err("no room".into())));
        assert!(matches!(&updater, Updater::Failed(why) if why == "no room"));
    }
}
