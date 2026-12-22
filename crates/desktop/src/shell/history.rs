//! Where the user was: the sessions looked at, in the order they were, for the mouse's back and
//! forward buttons and the keys that do the same.
//!
//! The shell says where the user is at every frame ([`History::see`]), so every way of getting
//! somewhere is remembered (the sidebar, the spotlight, a notification) and none can be left out.
//! A place is a session, with the subagent open in its conversation's place. The empty page of a
//! session that has yet to start is nowhere to come back to, and a session or an agent that was
//! deleted since is passed over.

/// How many places are remembered in each direction.
const DEPTH: usize = 50;

/// Somewhere the user looked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Place {
    /// The agent whose session it is.
    pub agent: String,
    /// The session.
    pub session: String,
    /// The subagent (its tool call's id) open in the conversation's place, if one was.
    pub sub: Option<String>,
}

impl Place {
    /// Whether this is the session `session` of `agent` showing `sub`.
    fn is(&self, agent: &str, session: &str, sub: Option<&str>) -> bool {
        self.agent == agent && self.session == session && self.sub.as_deref() == sub
    }
}

/// The places behind the user and, after going back, those ahead.
#[derive(Debug, Default)]
pub(super) struct History {
    /// Where the user is, as last seen; `None` for nowhere to come back to.
    here: Option<Place>,
    /// Where they were before, the latest last.
    back: Vec<Place>,
    /// Where they came back from, the nearest last.
    forward: Vec<Place>,
}

impl History {
    /// Whether the user was last seen at that session of `agent`, showing `sub`. Asked every frame, so
    /// that a place is only made ([`History::see`]) when it is another one.
    pub fn is_at(&self, agent: &str, session: &str, sub: Option<&str>) -> bool {
        self.here.as_ref().is_some_and(|here| here.is(agent, session, sub))
    }

    /// Whether the user was last seen nowhere to come back to.
    pub fn is_nowhere(&self) -> bool {
        self.here.is_none()
    }

    /// The user is at `now` (`None`: nowhere to come back to). Another place than the last one seen
    /// was gone to by hand: the one left can be gone back to, and what lay ahead is forgotten.
    pub fn see(&mut self, now: Option<Place>) {
        if now == self.here {
            return;
        }
        if let Some(left) = self.here.take() {
            keep(&mut self.back, left);
            self.forward.clear();
        }
        self.here = now;
    }

    /// The nearest place behind (`back`) or ahead that is still `known`, which the user is taken to:
    /// where they are can be returned to from there. `None` when there is none, and nothing changes.
    pub fn step(&mut self, back: bool, known: impl Fn(&Place) -> bool) -> Option<Place> {
        let (from, to) = if back { (&mut self.back, &mut self.forward) } else { (&mut self.forward, &mut self.back) };
        // What is gone is dropped on the way; where the user already is, is not a step.
        let place = loop {
            let place = from.pop()?;
            if known(&place) && self.here.as_ref() != Some(&place) {
                break place;
            }
        };
        if let Some(left) = self.here.replace(place.clone()) {
            keep(to, left);
        }
        Some(place)
    }

    /// `session` is the agent `agent`'s from now on: the places in it are still there to go back to.
    pub fn moved(&mut self, session: &str, agent: &str) {
        let places = self.here.iter_mut().chain(&mut self.back).chain(&mut self.forward);
        places.filter(|place| place.session == session).for_each(|place| agent.clone_into(&mut place.agent));
    }

    /// The step went to `now`, which may be less than was asked for (a subagent that is gone): that
    /// is where the user is, without it counting as a place gone to by hand.
    pub fn arrive(&mut self, now: Option<Place>) {
        self.here = now;
    }
}

/// Adds `place` to `places`, unless it is the one added last, and lets go of the oldest beyond
/// [`DEPTH`].
fn keep(places: &mut Vec<Place>, place: Place) {
    if places.last() == Some(&place) {
        return;
    }
    if places.len() == DEPTH {
        places.remove(0);
    }
    places.push(place);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(session: &str) -> Place {
        Place { agent: "scout".into(), session: session.into(), sub: None }
    }

    fn name(place: Option<Place>) -> String {
        place.map(|place| place.session).unwrap_or_default()
    }

    #[test]
    fn back_and_forward_go_through_the_places_seen() {
        let mut history = History::default();
        assert!(history.is_nowhere() && history.step(true, |_| true).is_none(), "nowhere to go at first");
        for session in ["a", "b", "c"] {
            history.see(Some(at(session)));
            history.see(Some(at(session)));
        }
        assert!(history.is_at("scout", "c", None) && !history.is_at("scout", "c", Some("call")));
        assert_eq!(name(history.step(true, |_| true)), "b");
        assert_eq!(name(history.step(true, |_| true)), "a");
        assert!(history.step(true, |_| true).is_none(), "the first place has nothing behind it");
        assert_eq!(name(history.step(false, |_| true)), "b");
        // Going somewhere by hand forgets what lay ahead.
        history.see(Some(at("d")));
        assert!(history.step(false, |_| true).is_none());
        assert_eq!(name(history.step(true, |_| true)), "b");
        assert_eq!(name(history.step(false, |_| true)), "d");
    }

    #[test]
    fn what_is_gone_is_passed_over_and_an_empty_page_is_no_place() {
        let mut history = History::default();
        for session in ["a", "b", "c"] {
            history.see(Some(at(session)));
        }
        // A new session's empty page, then its first message: back goes to where the user was before.
        history.see(None);
        assert!(history.is_nowhere());
        history.see(Some(at("d")));
        assert_eq!(name(history.step(true, |_| true)), "c");
        // `b` was deleted: it is passed over, and forgotten.
        assert_eq!(name(history.step(true, |place| place.session != "b")), "a");
        assert_eq!(name(history.step(false, |_| true)), "c", "not through what is gone");
        // From an empty page, back goes to the session that was left for it, and there is no way forward to
        // the empty page.
        history.see(None);
        assert_eq!(name(history.step(true, |_| true)), "c");
        assert!(history.step(false, |_| true).is_none());
        // A subagent open in a conversation's place is a place of its own.
        let inside = Some(Place { sub: Some("call".into()), ..at("c") });
        history.see(inside.clone());
        assert_eq!(history.step(true, |_| true), Some(at("c")));
        assert_eq!(history.step(false, |_| true), inside);
        // What a step arrived at is where the user is, whatever was asked for.
        history.arrive(Some(at("c")));
        assert!(history.is_at("scout", "c", None));
    }

    #[test]
    fn only_so_many_places_are_remembered() {
        let mut history = History::default();
        for number in 0..DEPTH + 20 {
            history.see(Some(at(&number.to_string())));
        }
        let mut steps = 0;
        while history.step(true, |_| true).is_some() {
            steps += 1;
        }
        assert_eq!(steps, DEPTH);
        assert!(history.is_at("scout", "19", None), "the oldest were let go of");
    }
}
