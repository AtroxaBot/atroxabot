//! The sound of other programs while the user dictates: lowered, or paused where it can be, as they begin
//! to speak, and as it was when they are done ([`Quieter`]). A microphone hears what the speakers play,
//! and so does whoever is spoken to.
//!
//! A thread of its own does it, started with the first dictation that wants it and never before: it
//! lowers what plays over a tenth of a second and brings it back over a whole one, so that neither is a
//! jolt. Whatever ends the dictation, and whatever ends the app, what was lowered comes back: the thread
//! puts it back as it goes, and what it lowered is written down first ([`Lowered`]), for the app that
//! starts after one that ended badly. What a system lets be done to the others is its [`Sound`]; only
//! Windows has one ([`QUIETS`]).

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use atroxabot_core::speech::Lowered;

use crate::log;

/// The other programs' sound on this system.
#[cfg(windows)]
type Theirs = super::platform::quiet::Others;
#[cfg(not(windows))]
type Theirs = Nothing;

/// Whether other programs' sound can be lowered and paused here.
pub const QUIETS: bool = cfg!(windows);

/// How loud other programs are while the user speaks, of how loud they were.
pub(super) const LOW: f32 = 0.2;
/// How long going down takes, and coming back.
const DOWN: Duration = Duration::from_millis(120);
const UP: Duration = Duration::from_secs(1);
/// How often the volumes are moved on the way.
const STEP: Duration = Duration::from_millis(15);

/// The sound the other programs play, as a system lets it be changed. Dropped, everything is as it was.
pub trait Sound: Sized {
    /// Runs `work` on this thread with whatever asking for sound needs.
    fn with(work: impl FnOnce());
    /// The programs that play right now. Nothing is changed.
    fn playing() -> Self;
    /// What the system remembers their volumes by, with how loud each was.
    fn kept(&self) -> Vec<(String, f32)>;
    /// Puts every program at `level` of how loud it was, from 0 to 1.
    fn lower(&mut self, level: f32);
    /// Pauses what can be paused.
    fn pause(&mut self);
    /// Plays again what was paused.
    fn play(&mut self);
    /// Puts the programs named in `left` back at how loud they were, where they still stand as a lowering
    /// leaves them.
    fn mend(left: &[(String, f32)]);
}

/// The sound of other programs where a program cannot change it: nothing plays that it knows of.
#[cfg(any(not(windows), test))]
struct Nothing;

#[cfg(any(not(windows), test))]
impl Sound for Nothing {
    fn with(work: impl FnOnce()) {
        work();
    }

    fn playing() -> Self {
        Self
    }

    fn kept(&self) -> Vec<(String, f32)> {
        Vec::new()
    }

    fn lower(&mut self, _level: f32) {}

    fn pause(&mut self) {}

    fn play(&mut self) {}

    fn mend(_left: &[(String, f32)]) {}
}

/// What the thread is told.
enum Order {
    /// The user begins to speak. `pause`: what can be paused is, the rest is lowered.
    Begin { pause: bool },
    /// They are done.
    End,
}

/// Lowers the sound of other programs while the user speaks. Dropped, everything is as it was.
#[derive(Default)]
pub struct Quieter {
    orders: Option<Sender<Order>>,
    runs: Option<JoinHandle<()>>,
}

impl Quieter {
    /// The user begins to speak. `pause`: what plays through the system's media controls is paused, and
    /// only the rest lowered.
    pub fn begin(&mut self, pause: bool) {
        if let Some(orders) = self.start() {
            let _ = orders.send(Order::Begin { pause });
        }
    }

    /// They are done: what was lowered comes back, and what was paused plays again.
    pub fn end(&mut self) {
        if let Some(orders) = &self.orders {
            let _ = orders.send(Order::End);
        }
    }

    /// Puts back what an app that ended badly left lowered, if one did: the thread looks as it starts.
    pub fn mend(&mut self) {
        if self.orders.is_none() && QUIETS && Lowered::left() {
            self.start();
        }
    }

    /// The thread, which is started if it does not run. None where nothing can be lowered.
    fn start(&mut self) -> Option<&Sender<Order>> {
        if self.orders.is_none() && QUIETS {
            let (orders, heard) = mpsc::channel();
            let runs = thread::Builder::new().name("atroxabot-quiet".to_owned());
            match runs.spawn(move || run::<Theirs>(&heard, true)) {
                Ok(runs) => (self.orders, self.runs) = (Some(orders), Some(runs)),
                Err(e) => log::error(format!("other programs' sound cannot be lowered: {e}")),
            }
        }
        self.orders.as_ref()
    }
}

impl Drop for Quieter {
    fn drop(&mut self) {
        // With nobody to tell it anything the thread puts everything back and ends: that is waited for,
        // or the app would be gone before it did.
        drop(self.orders.take());
        if let Some(runs) = self.runs.take() {
            let _ = runs.join();
        }
    }
}

/// Where `level` goes in one step: down to [`LOW`] while the user speaks, back up to 1 after.
fn stepped(level: f32, speaking: bool) -> f32 {
    let step = |whole: Duration| (1.0 - LOW) * STEP.as_secs_f32() / whole.as_secs_f32();
    if speaking { (level - step(DOWN)).max(LOW) } else { (level + step(UP)).min(1.0) }
}

/// The thread: lowers what plays while the user speaks and brings it back after, until nobody tells it
/// anything any more. `written`: what is lowered is written down for as long as it is.
fn run<S: Sound>(orders: &Receiver<Order>, written: bool) {
    S::with(|| {
        // What an app that ended badly left lowered.
        if written && let Some(left) = Lowered::load() {
            S::mend(&left.0);
            Lowered::forget();
        }
        let mut theirs: Option<S> = None;
        let (mut level, mut speaking) = (1.0, false);
        loop {
            // With nothing lowered there is nothing to do until the user speaks.
            let order = match &theirs {
                Some(_) => orders.recv_timeout(STEP),
                None => orders.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match order {
                Ok(Order::Begin { pause }) => {
                    let found = theirs.get_or_insert_with(|| {
                        let found = S::playing();
                        let kept = Lowered(found.kept());
                        if written
                            && !kept.0.is_empty()
                            && let Err(e) = kept.save()
                        {
                            log::error(format!("what is lowered could not be written down: {e}"));
                        }
                        found
                    });
                    if pause {
                        found.pause();
                    }
                    speaking = true;
                }
                Ok(Order::End) => {
                    speaking = false;
                    if let Some(found) = &mut theirs {
                        found.play();
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            let Some(found) = &mut theirs else { continue };
            level = stepped(level, speaking);
            found.lower(level);
            if !speaking && level >= 1.0 {
                theirs = None;
                if written {
                    Lowered::forget();
                }
            }
        }
        // Dropped, everything is as it was.
        if theirs.take().is_some() && written {
            Lowered::forget();
        }
    });
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// What was done to the sound, in the order it was.
    static DONE: Mutex<Vec<String>> = Mutex::new(Vec::new());

    /// Writes down that `what` was done.
    fn note(what: impl Into<String>) {
        DONE.lock().expect("no test ended badly").push(what.into());
    }

    /// Sound that only writes down what is done to it.
    struct Told;

    impl Sound for Told {
        fn with(work: impl FnOnce()) {
            work();
        }

        fn playing() -> Self {
            note("found");
            Self
        }

        fn kept(&self) -> Vec<(String, f32)> {
            vec![("a player".to_owned(), 0.5)]
        }

        fn lower(&mut self, level: f32) {
            note(format!("{level:.2}"));
        }

        fn pause(&mut self) {
            note("paused");
        }

        fn play(&mut self) {
            note("plays");
        }

        fn mend(_left: &[(String, f32)]) {
            note("mended");
        }
    }

    impl Drop for Told {
        fn drop(&mut self) {
            note("as it was");
        }
    }

    #[test]
    fn sound_goes_down_quickly_and_comes_back_slowly() {
        let steps = |speaking: bool, from: f32, to: f32| {
            let (mut level, mut steps) = (from, 0_u32);
            while (level - to).abs() > f32::EPSILON && steps < 1_000 {
                level = stepped(level, speaking);
                steps += 1;
            }
            (steps, level)
        };
        let (down, low) = steps(true, 1.0, LOW);
        let (up, back) = steps(false, LOW, 1.0);
        assert!((low - LOW).abs() < f32::EPSILON && (back - 1.0).abs() < f32::EPSILON, "it arrives: {low}, {back}");
        assert!((7..=9).contains(&down), "about a tenth of a second: {down} steps");
        assert!((64..=68).contains(&up), "about a second: {up} steps");
        // Never below what is asked for, never louder than it was.
        assert!(stepped(LOW, true) >= LOW && stepped(1.0, false) <= 1.0);
        // Turned round half way, it goes on from where it is.
        assert!(stepped(0.6, true) < 0.6 && stepped(0.6, false) > 0.6);
    }

    /// What was done so far.
    fn so_far() -> Vec<String> {
        DONE.lock().expect("no test ended badly").clone()
    }

    /// Waits until what was done is as `until` says: for as long as a busy computer may take, never for a
    /// time that was guessed.
    fn wait(until: impl Fn(&[String]) -> bool) {
        let start = std::time::Instant::now();
        while !until(&so_far()) {
            assert!(start.elapsed() < Duration::from_secs(30), "it never came: {:?}", so_far());
            thread::sleep(Duration::from_millis(2));
        }
    }

    /// The levels the sound was put at, of what was done.
    fn levels(done: &[String]) -> Vec<f32> {
        done.iter().filter_map(|what| what.parse().ok()).collect()
    }

    #[test]
    fn what_is_lowered_comes_back_whatever_ends_it() {
        // A thread as the app has it, with sound that only writes down what is done to it.
        let begin = || {
            DONE.lock().expect("no test ended badly").clear();
            let (tell, told) = mpsc::channel();
            (tell, thread::spawn(move || run::<Told>(&told, false)))
        };
        let last = |done: &[String], what: &str| done.last().is_some_and(|last| last == what);

        // A dictation: down, held, and back up once it is over; then it is let go of.
        let (tell, runs) = begin();
        tell.send(Order::Begin { pause: true }).expect("a thread that listens");
        wait(|done| last(done, "0.20"));
        tell.send(Order::End).expect("a thread that listens");
        wait(|done| last(done, "as it was"));
        drop(tell);
        runs.join().expect("it ends");
        let done = so_far();
        assert_eq!((done[0].as_str(), done[1].as_str()), ("found", "paused"));
        let (moved, plays) = (levels(&done), done.iter().position(|what| what == "plays").expect("it plays again"));
        let lowest = moved.iter().copied().fold(1.0, f32::min);
        assert!((lowest - LOW).abs() < 0.001 && moved.last().is_some_and(|last| *last >= 1.0), "{moved:?}");
        assert!(done[..plays].iter().any(|what| what == "0.20"), "it was down before it came back");
        assert!(moved.windows(2).all(|pair| (pair[1] - pair[0]).abs() < 0.11), "no jolt on the way: {moved:?}");
        assert_eq!(done.iter().filter(|what| *what == "found").count(), 1);
        assert_eq!(done.iter().filter(|what| *what == "as it was").count(), 1);

        // The app ends in the middle of one: nothing waits for the way back.
        let (tell, runs) = begin();
        tell.send(Order::Begin { pause: false }).expect("a thread that listens");
        wait(|done| !levels(done).is_empty());
        drop(tell);
        runs.join().expect("it ends");
        let done = so_far();
        assert_eq!((done[0].as_str(), done.last().map(String::as_str)), ("found", Some("as it was")));
        assert!(!done.iter().any(|what| what == "paused" || what == "plays"));

        // The next one begins while the sound still comes back: it goes down again from where it is, with
        // the volumes it found the first time.
        let (tell, runs) = begin();
        tell.send(Order::Begin { pause: false }).expect("a thread that listens");
        wait(|done| last(done, "0.20"));
        tell.send(Order::End).expect("a thread that listens");
        wait(|done| levels(done).last().is_some_and(|level| *level > LOW + 0.01));
        tell.send(Order::Begin { pause: false }).expect("a thread that listens");
        wait(|done| last(done, "0.20"));
        drop(tell);
        runs.join().expect("it ends");
        let done = so_far();
        assert_eq!(done.iter().filter(|what| *what == "found").count(), 1);
        assert!(levels(&done).iter().all(|level| *level < 1.0), "never all the way back in between");

        // And nobody spoke: nothing is looked for.
        let (tell, runs) = begin();
        tell.send(Order::End).expect("a thread that listens");
        drop(tell);
        runs.join().expect("it ends");
        assert_eq!(so_far(), Vec::<String>::new());
    }

    /// Lowers what plays on this computer for half a second, as a dictation does, and waits for it to come
    /// back: what is lowered is written down for exactly that long.
    #[test]
    #[ignore = "lowers what plays on this computer for a moment"]
    fn live_the_user_speaks_for_a_moment() {
        let playing = {
            let mut playing = 0;
            Theirs::with(|| playing = Theirs::playing().kept().len());
            playing
        };
        println!("{playing} programs play");
        let mut quieter = Quieter::default();
        quieter.begin(false);
        thread::sleep(Duration::from_millis(500));
        assert_eq!(Lowered::left(), playing > 0 && QUIETS, "written down while it is lowered");
        quieter.end();
        thread::sleep(UP + Duration::from_millis(400));
        assert!(!Lowered::left(), "and no longer once it is back");
        // Ended in the middle, it is back at once.
        quieter.begin(false);
        thread::sleep(Duration::from_millis(300));
        drop(quieter);
        assert!(!Lowered::left());
    }

    #[test]
    fn nothing_runs_before_the_user_speaks() {
        let mut quieter = Quieter::default();
        quieter.end();
        assert!(quieter.orders.is_none() && quieter.runs.is_none(), "no thread for nobody");
        // Where nothing can be changed, nothing plays and nothing is.
        let mut nothing = Nothing::playing();
        Nothing::with(|| Nothing::mend(&[]));
        nothing.lower(LOW);
        nothing.pause();
        nothing.play();
        assert!(nothing.kept().is_empty());
    }
}
