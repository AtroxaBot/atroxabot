//! Asking where an account's plan limits stand. A Claude account's replies
//! report the windows their turn counted against (`AgentEvent::Limits`);
//! asking Claude Code (its own `/usage`, through `atroxabot_core::claude_usage`)
//! gives every window at once: a model's week while another model is used,
//! and a limit reset on claude.ai. A Codex account is asked by reading it
//! anew, which brings its limits along. An Antigravity account's replies say
//! nothing of them: its own `/usage` is all there is.
//!
//! The app asks only about an account whose limits are on screen, and
//! seldom: when the side panel shows them while the window has the user's
//! attention and they were last asked about ten minutes ago or more; when
//! the user comes back to the window a minute or more after that; when the
//! statistics open; and when the refresh icon by them is clicked. Nothing
//! runs on a timer or while the window is in the background. Claude Code
//! answers from what it fetched in the last minute, so asking sooner gains
//! nothing.
//!
//! Antigravity is asked more seldom still ([`Shell::show_limits`]): Google's
//! people had its `/usage` be for a user who looks and not for a timer, and
//! every question starts the binary. So limits that stay on screen are not
//! asked about again, however long a turn runs: only when they come on
//! screen, when the user comes back to the window or opens the statistics
//! (each at most every ten minutes), and by the refresh icon.
//!
//! Anthropic calls the request experimental, and Google documents the
//! command but not the words of its answer. A check that fails leaves the
//! numbers as they were last reported (and they say since when, once
//! they are old). One the tool refuses, or answers in a shape not known
//! here, is said under them and not made again by itself until the app
//! starts again: the app needs an update then, or the tool does.

use atroxabot_core::{Agent, Connection, ConnectionKind, Limits, PlanCheck, PlanError, unix_now};

use super::limits::OutOfLimits;
use super::{Shell, order_windows};
use crate::app::Action;

/// How old the last check of limits on screen may be before they are
/// checked again, in seconds.
pub(super) const RECHECK: u64 = 10 * 60;
/// How old it may be when the user comes back to the window or opens the
/// statistics: Claude Code answers from what it fetched in the last minute.
pub(super) const SOON: u64 = 60;

/// Why an account is not asked by itself any more, until the app starts
/// again or the user asks by hand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Halted {
    /// What is said of it under the limits.
    pub said: &'static str,
    /// What the tool answered.
    pub why: String,
}

impl Halted {
    /// What `error` means for an account of `kind`; `None` for one that may be gone the next time.
    fn by(error: PlanError, kind: Option<ConnectionKind>) -> Option<Self> {
        let antigravity = kind == Some(ConnectionKind::Antigravity);
        let (said, why) = match error {
            PlanError::Unknown(why) if antigravity => ("Not checked: Antigravity's /usage has changed.", why),
            PlanError::Unknown(why) => ("Not checked: Claude Code's /usage has changed.", why),
            PlanError::Outdated(why) => ("Update Antigravity to see its limits.", why),
            // It could not be started or did not answer (the app logs why): asked again later.
            PlanError::Failed(_) => return None,
        };
        Some(Self { said, why })
    }
}

/// How asking about one account's plan limits goes.
#[derive(Debug, Clone, Default)]
pub(super) struct Check {
    /// When it was last asked, or answered with its limits unasked (Codex,
    /// when read), in Unix seconds; 0 never.
    asked: u64,
    /// An answer is awaited.
    running: bool,
    /// Why its tool's answer was not one the app knows: only a click
    /// asks it again.
    halted: Option<Halted>,
}

impl Check {
    /// Whether to ask again at `now`, the last time being at least `every`
    /// seconds ago (0: whenever). A check the user asks for `by_hand` is
    /// made even when the answer was not understood last time.
    fn due(&self, now: u64, every: u64, by_hand: bool) -> bool {
        !self.running && (by_hand || self.halted.is_none()) && now.saturating_sub(self.asked) >= every
    }
}

impl Shell {
    /// Asks where the plan limits of the account `account` stand, when they
    /// were last asked about `every` seconds ago or more (0: at once). Not
    /// while an answer is awaited, of an account that cannot answer (not
    /// signed in, an API provider), or (unless asked `by_hand`) once its
    /// tool's answer was not understood. Antigravity is asked `by_hand` or
    /// not again within [`RECHECK`].
    pub(super) fn check_limits(&mut self, account: &str, every: u64, by_hand: bool, actions: &mut Vec<Action>) {
        let now = unix_now();
        // Looked at on every frame the panel draws: the cheap part first.
        if !self.checks.get(account).is_none_or(|check| check.due(now, every, by_hand)) {
            return;
        }
        let Some(connection) = self.config.connection(account).filter(|connection| self.can_check(connection)) else {
            return;
        };
        let check = self.checks.entry(account.to_owned()).or_default();
        if connection.kind == ConnectionKind::Antigravity && !by_hand && !check.due(now, every.max(RECHECK), false) {
            return;
        }
        (check.running, check.asked) = (true, now);
        actions.push(match connection.kind {
            ConnectionKind::Codex => Action::ProbeCodex(Box::new(connection)),
            _ => Action::CheckLimits(Box::new(connection)),
        });
    }

    /// The side panel shows the limits of `connection` while the window has
    /// the user's attention (called on every such frame): they are asked
    /// about when they are due. Antigravity's are only as they come on
    /// screen: ones that stay there are no reason to ask again.
    pub(super) fn show_limits(&mut self, connection: &Connection, actions: &mut Vec<Action>) {
        if connection.kind == ConnectionKind::Antigravity {
            // One not known to be signed in yet did not come on screen: it is asked once it is.
            if self.limits_shown.as_ref() == Some(&connection.id) || !self.can_check(connection) {
                return;
            }
            self.limits_shown = Some(connection.id.clone());
        } else {
            self.limits_shown = None;
        }
        self.check_limits(&connection.id, RECHECK, false, actions);
    }

    /// Whether a tool tells an app the plan limits of an account of `kind`.
    /// Grok says nothing of them to a client, and reading them the way its own
    /// app does would take its sign-in, which is never the app's to touch.
    pub(super) fn tells_limits(kind: ConnectionKind) -> bool {
        matches!(kind, ConnectionKind::ClaudeAgent | ConnectionKind::Codex | ConnectionKind::Antigravity)
    }

    /// Whether the plan limits of `connection` can be asked about: it is an
    /// account whose tool tells them, and it is signed in.
    pub(super) fn can_check(&self, connection: &Connection) -> bool {
        Self::tells_limits(connection.kind) && self.signed_in(connection)
    }

    /// The window has the user's attention again: limits on screen that may
    /// have changed meanwhile (on claude.ai, say) are checked.
    pub(super) fn check_shown_limits(&mut self, actions: &mut Vec<Action>) {
        if self.config.panel
            && let Some(account) = self.limits_account()
        {
            self.check_limits(&account, SOON, false, actions);
        }
        if matches!(self.modal, Some(super::Modal::Stats(_))) {
            self.check_every_account(actions);
        }
    }

    /// The statistics show every account's limits: each is checked.
    pub(super) fn check_every_account(&mut self, actions: &mut Vec<Action>) {
        for connection in self.config.all_connections() {
            self.check_limits(&connection.id, SOON, false, actions);
        }
    }

    /// Whether the plan limits of `account` are being asked about.
    pub(super) fn checking(&self, account: &str) -> bool {
        self.checks.get(account).is_some_and(|check| check.running)
    }

    /// Why the limits of `account` are not asked about by themselves any
    /// more, if they are not.
    pub(super) fn check_halted(&self, account: &str) -> Option<&Halted> {
        self.checks.get(account).and_then(|check| check.halted.as_ref())
    }

    /// Claude Code or Antigravity answered (or could not) where the plan
    /// limits of the account `account` stand.
    pub fn limits_checked(&mut self, account: &str, result: Result<PlanCheck, PlanError>, actions: &mut Vec<Action>) {
        let kind = self.config.connection(account).map(|connection| connection.kind);
        let check = self.checks.entry(account.to_owned()).or_default();
        check.running = false;
        match result {
            Ok(PlanCheck::Limits { limits, complete }) => {
                check.halted = None;
                self.take_limits(account, limits, complete, actions);
            }
            // Answered as expected, with nothing to show: asked again later.
            Ok(PlanCheck::NoPlan | PlanCheck::Unavailable) => check.halted = None,
            Err(error) => {
                if let Some(halted) = Halted::by(error, kind) {
                    check.halted = Some(halted);
                }
            }
        }
    }

    /// Codex was read for the account `account` (or could not be): its
    /// limits came along, if it had them.
    pub(super) fn codex_checked(&mut self, account: &str, limits: bool) {
        let check = self.checks.entry(account.to_owned()).or_default();
        check.running = false;
        if limits {
            check.asked = unix_now();
        }
    }

    /// Takes in what a check said of the limits of `account`. A limit that
    /// stopped it and is behind it now is over: the sessions waiting to go
    /// on with it (on it, or with any account of its kind when another may
    /// take over) that it was out for and is not any more are looked at
    /// again at once.
    fn take_limits(&mut self, account: &str, limits: Limits, complete: bool, actions: &mut Vec<Action>) {
        let switching = self.out_of_limits() == OutOfLimits::Switch;
        // Each waiting session that could go on with the account, and whether the account was out for it.
        let waiting: Vec<(String, Agent, bool)> = (self.threads.iter())
            .filter(|(_, thread)| thread.resume.is_some())
            .filter_map(|(id, _)| Some((id.clone(), self.agent_of(id)?)))
            .filter(|(_, agent)| agent.connection == account || (switching && self.kin(&agent.connection, account)))
            .map(|(id, agent)| {
                let was_out = self.out_until(account, &agent).is_some();
                (id, agent, was_out)
            })
            .collect();
        take_check(self.limits.entry(account.to_owned()).or_default(), limits, complete, unix_now());
        actions.push(Action::SaveLimits(self.limits.clone()));
        let waiting: Vec<String> = (waiting.into_iter())
            .filter(|(_, agent, was_out)| *was_out && self.out_until(account, agent).is_none())
            .map(|(id, _, _)| id)
            .collect();
        let now = unix_now();
        for session in waiting {
            if let Some(resume) = self.threads.get_mut(&session).and_then(|thread| thread.resume.as_mut()) {
                resume.at = resume.at.min(now);
            }
        }
    }
}

/// Takes what a check said of an account's limits (`new`) into what is
/// `known` of them, at `now`. A `complete` check names every window, so one
/// it does not name is gone; otherwise a window it does not name (a model's
/// week, when Claude Code answered from what it kept) keeps what was last
/// said of it. A check says no status: a limit that was hit stands while a
/// window is still full, and is over once none is.
fn take_check(known: &mut Limits, new: Limits, complete: bool, now: u64) {
    if complete {
        known.windows = new.windows;
    } else {
        for window in new.windows {
            match known.windows.iter_mut().find(|old| old.name == window.name) {
                Some(old) => *old = window,
                None => known.windows.push(window),
            }
        }
    }
    order_windows(&mut known.windows);
    known.at = new.at;
    let full = known.windows.iter().any(|window| window.used >= 1.0 && (window.resets == 0 || window.resets > now));
    if known.status == "rejected" && !full {
        (known.status, known.resets) = ("allowed".to_owned(), 0);
        known.kind.clear();
    }
}

#[cfg(test)]
mod tests {
    use atroxabot_core::{AcpInfo, AgentEvent, ClaudeInfo, Config, LimitWindow};

    use super::*;
    use crate::shell::limits::Resume;

    fn window(name: &str, used: f64, resets: u64) -> LimitWindow {
        LimitWindow { name: name.into(), used, resets, label: String::new() }
    }

    fn names(limits: &Limits) -> Vec<(&str, f64)> {
        limits.windows.iter().map(|window| (window.name.as_str(), window.used)).collect()
    }

    #[test]
    fn a_check_says_every_window_or_only_those_it_knows() {
        let fable = || LimitWindow { label: "Fable".into(), ..window("seven_day_overage_included", 1.0, 900) };
        let mut known = Limits {
            at: 1,
            status: "rejected".into(),
            resets: 900,
            kind: String::new(),
            windows: vec![window("five_hour", 0.2, 50), window("seven_day", 0.5, 900), fable(), window("odd", 0.1, 0)],
        };
        // From what Claude Code kept: the plan's windows, nothing of Fable's week, which is still full.
        let kept = Limits {
            at: 2,
            windows: vec![window("five_hour", 0.3, 50), window("seven_day", 0.6, 900)],
            ..Limits::default()
        };
        take_check(&mut known, kept, false, 10);
        assert_eq!(
            names(&known),
            [("five_hour", 0.3), ("seven_day", 0.6), ("odd", 0.1), ("seven_day_overage_included", 1.0)]
        );
        assert_eq!((known.at, known.status.as_str(), known.resets), (2, "rejected", 900), "the limit still stands");
        // Reset on claude.ai: a complete check shows Fable's week empty, and what it does not name is gone.
        let reset = Limits {
            at: 3,
            windows: vec![
                window("five_hour", 0.3, 50),
                window("seven_day", 0.6, 900),
                LimitWindow { used: 0.0, ..fable() },
            ],
            ..Limits::default()
        };
        take_check(&mut known, reset, true, 10);
        assert_eq!(names(&known), [("five_hour", 0.3), ("seven_day", 0.6), ("seven_day_overage_included", 0.0)]);
        assert_eq!(known.windows[2].label, "Fable");
        assert_eq!((known.at, known.status.as_str(), known.resets), (3, "allowed", 0), "the limit is over");
        // A full window that has started over by now is no limit either.
        let mut known = Limits { status: "rejected".into(), resets: 5, ..Limits::default() };
        take_check(&mut known, Limits { windows: vec![window("five_hour", 1.0, 5)], ..Limits::default() }, true, 10);
        assert_eq!(known.status, "allowed");
    }

    #[test]
    fn checks_are_made_seldom_and_never_twice_at_once() {
        let check = Check { asked: 100, ..Check::default() };
        assert!(!check.due(100 + RECHECK - 1, RECHECK, false) && check.due(100 + RECHECK, RECHECK, false));
        assert!(check.due(100, 0, false), "a click asks at once");
        let running = Check { running: true, ..Check::default() };
        assert!(!running.due(10_000, 0, true), "one at a time");
        let halted = Check { halted: Halted::by(PlanError::Unknown("refused".into()), None), ..Check::default() };
        assert!(!halted.due(10_000, RECHECK, false) && halted.due(10_000, 0, true), "only a click asks again");
    }

    #[test]
    fn a_limit_reset_elsewhere_is_seen_on_the_next_check() {
        let mut config = Config::default();
        let work = Connection { id: "work".into(), config_dir: "/accounts/work".into(), ..Connection::claude_agent() };
        config.connections.push(work);
        let mut shell = Shell::new(config, vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        shell.start(&mut actions);
        let account = Connection::CLAUDE_AGENT;
        // Not signed in yet: nothing to ask.
        shell.check_limits(account, 0, true, &mut actions);
        assert!(!actions.iter().any(|a| matches!(a, Action::CheckLimits(_))));
        let mut info = ClaudeInfo::default();
        info.account.email = "me@example.com".into();
        shell.claude_info(account, Ok(info));
        actions.clear();
        shell.check_limits(account, RECHECK, false, &mut actions);
        assert!(matches!(&actions[..], [Action::CheckLimits(asked)] if asked.id == account));
        actions.clear();
        shell.check_limits(account, 0, true, &mut actions);
        assert!(actions.is_empty() && shell.checking(account), "the answer is awaited");

        // A turn on Fable ran into its week; the session waits for it to lift, days from now.
        shell.send("Hello", false, Vec::new(), &mut actions);
        let session = shell.current.clone().unwrap();
        let resets = unix_now() + 3 * 86_400;
        let fable = LimitWindow { label: "Fable".into(), ..window("seven_day_overage_included", 1.0, resets) };
        let refused = Limits {
            at: unix_now(),
            status: "rejected".into(),
            resets,
            kind: String::new(),
            windows: vec![fable.clone()],
        };
        shell.agent_event(&session, AgentEvent::Limits(refused), &mut actions);
        shell.threads.get_mut(&session).unwrap().resume = Some(Resume { at: resets + 60, all_out: false });
        // Another session waits for the other account's limit.
        shell.new_session();
        shell.send("Elsewhere", false, Vec::new(), &mut actions);
        let elsewhere = shell.current.clone().unwrap();
        let other = shell.threads.get_mut(&elsewhere).unwrap();
        other.session.provider = "work".into();
        other.resume = Some(Resume { at: resets + 60, all_out: false });

        // The user reset it on claude.ai; the check says so: the session looks at once.
        let now = unix_now();
        let windows = vec![window("five_hour", 0.1, now + 600), LimitWindow { used: 0.0, ..fable }];
        let check = PlanCheck::Limits { limits: Limits { at: now, windows, ..Limits::default() }, complete: true };
        actions.clear();
        shell.limits_checked(account, Ok(check), &mut actions);
        assert!(!shell.checking(account) && actions.iter().any(|a| matches!(a, Action::SaveLimits(_))));
        assert_eq!(shell.out_until(account, &shell.agent_of(&session).unwrap()), None);
        assert!(shell.threads[&session].resume.as_ref().is_some_and(|resume| resume.at <= unix_now()));
        let theirs = shell.threads[&elsewhere].resume.as_ref().map(|resume| resume.at);
        assert_eq!(theirs, Some(resets + 60), "a wait for another account's limit stays as it was");
        assert_eq!(shell.limits[account].windows[1].label, "Fable");

        // Claude Code no longer answers as expected: said once, and asked again only by hand.
        shell.limits_checked(account, Err(PlanError::Unknown("refused".into())), &mut actions);
        let halted = shell.check_halted(account).expect("said");
        assert_eq!((halted.said, halted.why.as_str()), ("Not checked: Claude Code's /usage has changed.", "refused"));
        actions.clear();
        shell.check_limits(account, 0, false, &mut actions);
        assert!(actions.is_empty());
        shell.check_limits(account, 0, true, &mut actions);
        assert!(matches!(&actions[..], [Action::CheckLimits(_)]));
        shell.limits_checked(account, Ok(PlanCheck::Unavailable), &mut actions);
        assert_eq!(shell.check_halted(account), None, "answered as expected again");
    }

    /// The Antigravity account, as often as `actions` ask about it.
    fn asked<'a>(actions: &'a [Action]) -> Vec<&'a str> {
        let account = |action: &'a Action| match action {
            Action::CheckLimits(connection) => Some(connection.id.as_str()),
            _ => None,
        };
        actions.iter().filter_map(account).filter(|account| *account == "agy").collect()
    }

    #[test]
    fn antigravity_is_asked_when_the_user_looks_and_never_by_the_clock() {
        let mut config = Config::default();
        let agy = Connection { id: "agy".into(), ..Connection::antigravity("Antigravity") };
        config.connections.push(agy.clone());
        let mut shell = Shell::new(config, vec![Agent::new("Scout")], Vec::new());
        let mut actions = Vec::new();
        // Not known to be signed in: nothing to ask, and it did not come on screen yet.
        shell.show_limits(&agy, &mut actions);
        assert!(asked(&actions).is_empty());
        let info = AcpInfo { version: "1.6.3".into(), signed_in: true, ..AcpInfo::default() };
        shell.acp_info("agy", Ok(info));
        shell.show_limits(&agy, &mut actions);
        assert_eq!(asked(&actions), ["agy"]);
        actions.clear();
        let limits = Limits { at: 5, windows: vec![window("five_hour_gemini", 0.4, 0)], ..Limits::default() };
        shell.limits_checked("agy", Ok(PlanCheck::Limits { limits, complete: true }), &mut actions);
        assert_eq!(names(&shell.limits["agy"]), [("five_hour_gemini", 0.4)]);

        // Hours later they still stand on the screen: that alone is no reason to ask.
        let long_ago = |shell: &mut Shell| shell.checks.get_mut("agy").unwrap().asked -= 3 * 3_600;
        long_ago(&mut shell);
        actions.clear();
        shell.show_limits(&agy, &mut actions);
        assert!(asked(&actions).is_empty(), "nothing by the clock");
        // They come on screen again, after another account's: that is a look.
        shell.show_limits(&Connection::claude_agent(), &mut actions);
        shell.show_limits(&agy, &mut actions);
        assert_eq!(asked(&actions), ["agy"]);
        shell.limits_checked("agy", Err(PlanError::Failed("it did not answer in time".into())), &mut actions);
        assert_eq!(shell.check_halted("agy"), None, "asked again another time");

        // Coming back to the window soon after asks Claude Code, and not Antigravity.
        shell.checks.get_mut("agy").unwrap().asked -= SOON + 5;
        actions.clear();
        shell.check_limits("agy", SOON, false, &mut actions);
        assert!(asked(&actions).is_empty(), "each question starts the binary");
        shell.check_limits("agy", 0, true, &mut actions);
        assert_eq!(asked(&actions), ["agy"], "the refresh icon asks at once");

        // One too old to say: what helps is said, and it is not asked again by itself.
        shell.limits_checked("agy", Err(PlanError::Outdated("This one is 1.5.20.".into())), &mut actions);
        assert_eq!(shell.check_halted("agy").map(|halted| halted.said), Some("Update Antigravity to see its limits."));
        long_ago(&mut shell);
        actions.clear();
        shell.check_limits("agy", RECHECK, false, &mut actions);
        assert!(asked(&actions).is_empty());
    }
}
