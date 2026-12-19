//! What an API provider's account has left to spend, in the side panel, of
//! a provider that tells (DeepSeek's own API: `core/src/deepseek.rs`). Such
//! a provider sells by the token from a balance paid in advance, and a turn
//! stops where that is used up: the panel says how much is left before it
//! does, and where to add to it once it is gone.
//!
//! The app asks only about a provider whose balance is on screen, and
//! seldom, as it does of a plan's limits (`plan.rs`): when the side panel
//! shows it while the window has the user's attention and it was last asked
//! ten minutes ago or more; once a turn on that provider ended, which spent
//! some of it; and when the refresh icon by it is clicked. Nothing runs on a
//! timer or while the window is in the background. Asking costs nothing.
//!
//! What is shown is what the provider said, in the account's own currency:
//! never a figure the app worked out. In the hours the provider charges its
//! peak price a line says so, and when they end.

#![expect(clippy::many_single_char_names, reason = "p, t, x, y and w are the drawing code's names everywhere")]

use atroxabot_core::{Amount, Balance, Connection, unix_now};

use super::panel::{link, usage_row};
use super::widgets::field_label;
use super::{Shell, plan, until};
use crate::app::Action;
use crate::paint::{Painter, Rect};
use crate::theme;
use crate::tip::{Row, Tip};
use crate::ui::{Ui, icon, icon_button, id};

/// What resting the mouse on the line about the peak price explains.
const PEAK: &str = "DeepSeek charges twice its usual price from 01:00 to 04:00 and from 06:00 to 10:00 UTC, Monday \
    to Friday. A Chinese public holiday has no peak hours: the app does not know those days, and counts the cost \
    of that day too high.";

/// How asking what one provider's account has left goes, and what it last said.
#[derive(Debug, Clone, Default)]
pub(super) struct Standing {
    /// When it was last asked, in Unix seconds; 0 never, and again once the
    /// account spent more.
    asked: u64,
    /// An answer is awaited.
    running: bool,
    /// What it last said.
    known: Option<Balance>,
    /// Why it could not say, the last time it was asked.
    problem: Option<String>,
}

impl Standing {
    /// Whether to ask again at `now`, the last time being at least `every`
    /// seconds ago (0: whenever).
    fn due(&self, now: u64, every: u64) -> bool {
        !self.running && now.saturating_sub(self.asked) >= every
    }
}

/// A figure of an account in `currency` as it is shown: with the currency's
/// sign where it has one ("$12.34", "¥110.00"), else with its code
/// ("12.34 EUR").
fn shown(currency: &str, figure: &str) -> String {
    let (minus, figure) = figure.strip_prefix('-').map_or(("", figure), |rest| ("-", rest));
    match currency {
        "USD" => format!("{minus}${figure}"),
        "CNY" => format!("{minus}¥{figure}"),
        _ => format!("{minus}{figure} {currency}"),
    }
}

/// What resting the mouse on an amount opens: what it is made of, where the
/// provider says. `None` when it says no more than the amount.
fn parts_tip(amount: &Amount) -> Option<Tip> {
    let part = |name: &str, figure: &str| (!figure.is_empty()).then(|| Row::new(name, shown(&amount.currency, figure)));
    let rows: Vec<Row> =
        [part("Paid in", &amount.topped_up), part("Granted", &amount.granted)].into_iter().flatten().collect();
    (!rows.is_empty()).then(|| Tip { rows, ..Tip::card("Balance", shown(&amount.currency, &amount.total)) })
}

impl Shell {
    /// Asks what the account of the provider `account` has left, when it
    /// was last asked `every` seconds ago or more (0: at once). Not while
    /// an answer is awaited, nor of a provider that tells none.
    pub(super) fn check_balance(&mut self, account: &str, every: u64, actions: &mut Vec<Action>) {
        let now = unix_now();
        // Looked at on every frame the panel draws: the cheap part first.
        if !self.balances.get(account).is_none_or(|standing| standing.due(now, every)) {
            return;
        }
        let Some(connection) = self.config.connection(account).filter(Connection::tells_balance) else { return };
        let standing = self.balances.entry(account.to_owned()).or_default();
        (standing.running, standing.asked) = (true, now);
        actions.push(Action::CheckBalance(Box::new(connection)));
    }

    /// The provider `account` answered what its account has left, or why
    /// it could not. What it said before stays on screen when it could not.
    pub fn balance_checked(&mut self, account: &str, result: Result<Balance, String>) {
        let standing = self.balances.entry(account.to_owned()).or_default();
        standing.running = false;
        match result {
            Ok(balance) => (standing.known, standing.problem) = (Some(balance), None),
            Err(why) => standing.problem = Some(why),
        }
    }

    /// A turn on the provider `account` ended: it spent some of what was
    /// left, which is asked about again when it is next on screen.
    pub(super) fn balance_spent(&mut self, account: &str) {
        if let Some(standing) = self.balances.get_mut(account) {
            standing.asked = 0;
        }
    }

    /// What the account of `provider`, the one the top bar names
    /// ([`Shell::provider_in_use`]), has left where it tells: a row
    /// for each currency it holds (what it is made of opens beside it), in
    /// the danger colour once it is used up, with where to add to it. It
    /// is asked about by itself now and then while the window has the
    /// user's attention, and at once with the refresh icon by it. Returns
    /// where it ends (`y` itself for a provider that tells no balance).
    pub(super) fn draw_balance(
        &mut self,
        p: &mut Painter,
        ui: &mut Ui,
        (x, mut y, w): (f32, f32, f32),
        provider: Option<&Connection>,
        actions: &mut Vec<Action>,
    ) -> f32 {
        let t = p.theme;
        let Some(provider) = provider.filter(|provider| provider.tells_balance()) else { return y };
        let account = provider.id.as_str();
        if ui.focused {
            self.check_balance(account, plan::RECHECK, actions);
        }
        p.rect(Rect::new(x - 16.0, y, w + 32.0, 1.0), t.border, 0.0);
        y += 18.0;
        field_label(p, icon::WALLET, "BALANCE", x, y);
        let standing = self.balances.get(account);
        let checking = standing.is_some_and(|standing| standing.running);
        if icon_button(p, ui, Rect::new(x + w - 26.0, y - 6.0, 26.0, 26.0), icon::REFRESH, !checking) {
            self.check_balance(account, 0, actions);
        }
        y += 28.0;
        let standing = self.balances.get(account);
        let problem = standing.and_then(|standing| standing.problem.as_deref());
        let known = standing.and_then(|standing| standing.known.as_ref());
        let Some(balance) = known else {
            let note = match problem {
                _ if checking => "Checking…",
                Some(_) => "Could not be checked.",
                None => "Not checked yet.",
            };
            p.label(note, theme::SMALL, x, y, t.text_faint);
            if let Some(why) = problem.filter(|_| !checking) {
                ui.tip(id(("balance-problem", account)), Rect::new(x, y - 3.0, w, 24.0), || Tip::text(why));
            }
            return y + 34.0;
        };
        // An account that holds one currency says how much is left; one that holds more, of which.
        let several = balance.amounts.len() > 1;
        let ink = if balance.available { t.text } else { t.danger };
        for amount in &balance.amounts {
            let name = if several { amount.currency.as_str() } else { "Left" };
            let row = usage_row(p, ui, (x, y, w), (name, &shown(&amount.currency, &amount.total)), 24.0, ink);
            if let Some(tip) = parts_tip(amount) {
                ui.tip(id(("balance", account, &amount.currency)), row, || tip);
            }
            y += 24.0;
        }
        if !balance.available {
            p.label("Used up", theme::TINY, x, y + 1.0, t.text_faint);
            if let Some(page) = provider.top_up()
                && link(p, ui, "Top up", (x + w, y + 1.0))
            {
                actions.push(Action::OpenLink(page.to_owned()));
            }
            y += 22.0;
        }
        // The clock's time, except in a test's scene, which is drawn at an hour of its own.
        #[cfg(not(test))]
        let now = unix_now();
        #[cfg(test)]
        let now = self.clock.unwrap_or_else(unix_now);
        if let Some(ends) = provider.peak_until(now) {
            let line = format!("Peak price · ends {}", until(now, ends));
            p.label(&line, theme::TINY, x, y + 1.0, t.text_faint);
            ui.tip(id(("balance-peak", account)), Rect::new(x - 8.0, y - 3.0, w + 16.0, 22.0), || Tip::text(PEAK));
            y += 22.0;
        }
        if let Some(why) = problem {
            p.label("Could not be checked again.", theme::TINY, x, y + 1.0, t.text_faint);
            ui.tip(id(("balance-problem", account)), Rect::new(x - 8.0, y - 3.0, w + 16.0, 22.0), || Tip::text(why));
            y += 22.0;
        }
        y + 10.0
    }
}

#[cfg(test)]
mod tests {
    use atroxabot_core::{Agent, Config, ConnectionKind};

    use super::*;

    /// A shell whose one agent thinks through a provider at `address`.
    fn shell_on(address: &str) -> Shell {
        let provider = Connection {
            id: "p".into(),
            kind: ConnectionKind::OpenAi,
            name: "Provider".into(),
            base_url: address.into(),
            api_key: Some("secret".into()),
            ..Connection::default()
        };
        let agent = Agent { connection: "p".into(), ..Agent::new("Scout") };
        Shell::new(Config { connections: vec![provider], ..Config::default() }, vec![agent], Vec::new())
    }

    #[test]
    fn a_balance_is_asked_about_seldom() {
        let mut shell = shell_on("https://api.deepseek.com");
        let told =
            |shell: &Shell| shell.provider_in_use().filter(Connection::tells_balance).map(|provider| provider.id);
        assert_eq!(told(&shell).as_deref(), Some("p"));
        let mut actions = Vec::new();
        shell.check_balance("p", plan::RECHECK, &mut actions);
        assert!(matches!(&actions[..], [Action::CheckBalance(asked)] if asked.id == "p"), "never asked: now");
        // Not again while the answer is awaited, however it is asked.
        shell.check_balance("p", 0, &mut actions);
        assert_eq!(actions.len(), 1);
        let left = |total: &str, available| Balance {
            available,
            amounts: vec![Amount { currency: "USD".into(), total: total.into(), ..Amount::default() }],
        };
        shell.balance_checked("p", Ok(left("12.34", true)));
        // Nor a moment after it came, by itself; the refresh icon asks at once.
        shell.check_balance("p", plan::RECHECK, &mut actions);
        assert_eq!(actions.len(), 1);
        shell.check_balance("p", 0, &mut actions);
        assert_eq!(actions.len(), 2);
        shell.balance_checked("p", Err("offline".into()));
        let standing = &shell.balances["p"];
        assert_eq!(standing.known.as_ref().map(|known| known.amounts[0].total.as_str()), Some("12.34"));
        assert_eq!(standing.problem.as_deref(), Some("offline"), "what it said before stays, with why not now");
        // A turn spent some of it: it is asked about again when it is next on screen.
        shell.check_balance("p", plan::RECHECK, &mut actions);
        assert_eq!(actions.len(), 2);
        shell.balance_spent("p");
        shell.check_balance("p", plan::RECHECK, &mut actions);
        assert_eq!(actions.len(), 3);
        shell.balance_checked("p", Ok(left("0.00", false)));
        assert_eq!(shell.balances["p"].problem, None);

        // A provider that tells no balance is never asked for one.
        let mut other = shell_on("https://openrouter.ai/api/v1");
        let mut actions = Vec::new();
        assert!(told(&other).is_none());
        other.check_balance("p", 0, &mut actions);
        other.balance_spent("p");
        assert!(actions.is_empty() && other.balances.is_empty());
    }

    #[test]
    fn the_panel_asks_only_while_the_window_has_the_users_attention() {
        let mut shell = shell_on("https://api.deepseek.com");
        shell.config.panel = true;
        shell.send("Hi", false, Vec::new(), &mut Vec::new());
        let fonts = crate::text::Fonts::load();
        let (mut atlas, mut images) = (crate::text::GlyphAtlas::default(), crate::image::ImageAtlas::default());
        let view = Rect::new(0.0, 0.0, 1440.0, 900.0);
        let scheme = theme::Scheme::Black;
        // How often one frame, drawn with the window in front or not, asks for the balance.
        let mut asked = |shell: &mut Shell, focused: bool| {
            let (mut ui, mut instances, mut actions) = (Ui::default(), Vec::new(), Vec::new());
            (ui.focused, ui.mouse) = (focused, (-1.0, -1.0));
            ui.begin(1.0, 10.0);
            let mut p = Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, scheme.palette());
            shell.draw(&mut p, &mut ui, view, scheme, &mut actions);
            ui.end();
            actions.iter().filter(|action| matches!(action, Action::CheckBalance(_))).count()
        };
        assert_eq!(asked(&mut shell, false), 0, "not behind another window");
        assert_eq!(asked(&mut shell, true), 1, "the panel shows it: asked");
        assert_eq!(asked(&mut shell, true), 0, "not again while the answer is awaited");
        shell.balance_checked("p", Err("offline".into()));
        assert_eq!(asked(&mut shell, true), 0, "nor at every frame once it could not be checked");
        // A provider that tells none is drawn without a question.
        let mut other = shell_on("https://openrouter.ai/api/v1");
        other.config.panel = true;
        other.send("Hi", false, Vec::new(), &mut Vec::new());
        assert_eq!(asked(&mut other, true), 0);
    }

    #[test]
    fn amounts_are_shown_in_their_currency() {
        assert_eq!(shown("USD", "12.34"), "$12.34");
        assert_eq!(shown("CNY", "110.00"), "¥110.00");
        assert_eq!(shown("EUR", "3.5"), "3.5 EUR");
        assert_eq!(shown("USD", "-0.42"), "-$0.42", "an account in the red");
        let whole =
            Amount { currency: "USD".into(), total: "12.34".into(), granted: "2.34".into(), topped_up: "10.00".into() };
        let tip = parts_tip(&whole).expect("what it is made of");
        assert_eq!((tip.title.as_str(), tip.sum.as_str()), ("Balance", "$12.34"));
        let rows: Vec<(&str, &str)> = tip.rows.iter().map(|row| (row.name.as_str(), row.value.as_str())).collect();
        assert_eq!(rows, [("Paid in", "$10.00"), ("Granted", "$2.34")]);
        assert!(parts_tip(&Amount { currency: "USD".into(), total: "1".into(), ..Amount::default() }).is_none());
    }
}
