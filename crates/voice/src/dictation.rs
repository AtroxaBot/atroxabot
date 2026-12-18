//! Speaking a text: the microphone and the model that hears ([`crate::hear`]), from the moment somebody
//! starts to speak until their words are there.
//!
//! Nothing is open or loaded until then. The microphone is opened when they start and stays open a little
//! longer than they need it, so that starting again right after loses nothing of the first word; the model
//! stays for as long as the user wants. Whatever happens to either, what was said is not lost: a microphone
//! that went away ends the recording, and what was recorded is written.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::Error;
use crate::audio::{self, Io, Microphone, lock};
use crate::dsp::{Resampler, rms};
use crate::hear::{Ears, Heard, Listen, Model, RATE};

/// How often the microphone is read.
const TICK: Duration = Duration::from_millis(20);
/// How often the loudness is told.
const LEVELS: Duration = Duration::from_millis(33);
/// What is still recorded after they stopped: people let go of a key on their last syllable.
const TAIL: Duration = Duration::from_millis(200);
/// And at most this long while they are still heard.
const LONG_TAIL: Duration = Duration::from_millis(600);
/// How long the microphone stays open after it was used.
const LINGER: Duration = Duration::from_secs(20);
/// What the microphone heard right before they started, of one that was still open.
const BEFORE: usize = RATE as usize * 3 / 10;
/// A microphone that says nothing at all for this long has stopped.
const STALLED: Duration = Duration::from_secs(3);
/// Nothing but zeros for this long: the microphone is muted, or the system keeps it from the app.
const MUTED: usize = RATE as usize * 3 / 2;
/// Nobody speaks this long in one go: the key was forgotten.
const LONGEST: Duration = Duration::from_mins(30);
/// As loud as somebody still speaking, on the `i16` scale.
const SPEAKING: f32 = 350.0;

/// What a dictation is made with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Setup {
    /// The model that hears. `None`: none, and nothing can be dictated.
    pub model: Option<Model>,
    /// The microphone by name; the system's default if none.
    pub microphone: Option<String>,
}

/// What happens while somebody dictates, told on threads of the dictation's own.
#[derive(Debug, Clone, PartialEq)]
pub enum DictationEvent {
    /// The model is being loaded. What is said meanwhile is kept.
    Loading,
    /// The model is loaded.
    Ready {
        /// What it runs on, by name.
        device: String,
        /// That is a graphics card, rather than the processor.
        graphics: bool,
        /// Milliseconds it took to hear eight seconds, on this computer; 0 when that was not found out.
        pace: u32,
    },
    /// How quick the model was with what was just said: milliseconds for eight seconds of speech.
    Pace(u32),
    /// The model was put away, as it was not needed for a while.
    Asleep,
    /// The microphone is open, and they are listened to.
    Listening,
    /// How loud they are, `0..=1`.
    Level(f32),
    /// Nothing at all comes from the microphone: it is muted, or the system keeps it from the app.
    Muted,
    /// What was said so far.
    Partial {
        /// What will hardly change any more.
        sure: String,
        /// What follows it, as it sounds now.
        guess: String,
    },
    /// The recording ended by itself, and why. What was said so far is being written.
    Ended(String),
    /// What was said; empty when nothing was.
    Said(String),
    /// It did not work, and why. Nothing follows.
    Failed(String),
}

enum Order {
    Use(Setup),
    Wake,
    Start(Listen),
    Stop,
    Cancel,
}

/// Dictating, one text at a time. Dropping it stops everything.
#[derive(Debug)]
pub struct Dictation {
    orders: Sender<Order>,
}

/// Who is told what happens.
type Sink = Arc<Mutex<Box<dyn FnMut(DictationEvent) + Send>>>;

impl Dictation {
    /// A dictation that starts `program` (the app itself, see [`crate::hear`]) to hear. Nothing is started,
    /// opened or loaded before it is needed.
    ///
    /// # Errors
    /// Its threads could not be started.
    pub fn new(program: PathBuf, on: impl FnMut(DictationEvent) + Send + 'static) -> Result<Self, Error> {
        let on: Sink = Arc::new(Mutex::new(Box::new(on)));
        let heard = Arc::clone(&on);
        let ears = Ears::new(program, move |what| {
            let event = match what {
                Heard::Loading => DictationEvent::Loading,
                Heard::Ready { device, graphics, pace, .. } => DictationEvent::Ready { device, graphics, pace },
                Heard::Partial { sure, guess, .. } => DictationEvent::Partial { sure, guess },
                Heard::Done { text, pace, .. } => {
                    if pace > 0 {
                        lock(&heard)(DictationEvent::Pace(pace));
                    }
                    DictationEvent::Said(text)
                }
                Heard::Failed { why, .. } => DictationEvent::Failed(why),
                Heard::Asleep => DictationEvent::Asleep,
            };
            lock(&heard)(event);
        })?;
        let (orders, received) = mpsc::channel();
        let recorder = Recorder {
            ears,
            on,
            io: Arc::new(Io::new()),
            lost: Arc::default(),
            microphone: None,
            name: None,
            before: Vec::new(),
            speaking: None,
            unused: Instant::now(),
            fed: Instant::now(),
        };
        thread::Builder::new()
            .name("atroxabot-dictation".into())
            .spawn(move || recorder.run(&received))
            .map_err(Error::Thread)?;
        Ok(Self { orders })
    }

    fn send(&self, order: Order) {
        // The thread lives as long as this does.
        let _ = self.orders.send(order);
    }

    /// Uses `setup` from now on.
    pub fn set_up(&self, setup: Setup) {
        self.send(Order::Use(setup));
    }

    /// Loads the model now, so that the first words need not wait for it.
    pub fn wake(&self) {
        self.send(Order::Wake);
    }

    /// They start to speak. Whatever was being dictated is forgotten.
    pub fn start(&self, how: Listen) {
        self.send(Order::Start(how));
    }

    /// They are done: [`DictationEvent::Said`] follows.
    pub fn stop(&self) {
        self.send(Order::Stop);
    }

    /// Forget what they said: nothing follows.
    pub fn cancel(&self) {
        self.send(Order::Cancel);
    }
}

/// An open microphone, and what its sound goes through.
struct Open {
    _device: Microphone,
    resampler: Resampler,
}

/// Somebody who is speaking.
struct Speaking {
    since: Instant,
    /// When they said they were done.
    done: Option<Instant>,
    /// Samples that were nothing but zero, from the start on; none once anything was heard.
    zeros: Option<usize>,
    level_at: Instant,
}

/// The thread that records.
struct Recorder {
    ears: Ears,
    on: Sink,
    io: Arc<Io>,
    /// Why the microphone stopped working, if it did.
    lost: Arc<Mutex<Option<String>>>,
    microphone: Option<Open>,
    /// The microphone to use.
    name: Option<String>,
    /// What an open microphone heard last while nobody dictated.
    before: Vec<i16>,
    speaking: Option<Speaking>,
    /// Since when nobody needs the microphone.
    unused: Instant,
    /// When sound last came from it.
    fed: Instant,
}

impl Recorder {
    fn run(mut self, orders: &Receiver<Order>) {
        loop {
            // With no microphone open there is nothing to do until somebody asks.
            let order = if self.microphone.is_some() {
                match orders.recv_timeout(TICK) {
                    Ok(order) => Some(order),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            } else {
                match orders.recv() {
                    Ok(order) => Some(order),
                    Err(_) => return,
                }
            };
            match order {
                Some(Order::Use(setup)) => {
                    if self.name != setup.microphone {
                        self.name = setup.microphone;
                        // Another microphone from the next word on.
                        if self.speaking.is_none() {
                            self.microphone = None;
                        }
                    }
                    self.ears.hear_with(setup.model);
                }
                Some(Order::Wake) => self.ears.wake(),
                Some(Order::Start(how)) => self.start(how),
                Some(Order::Stop) => {
                    if let Some(speaking) = &mut self.speaking {
                        speaking.done.get_or_insert_with(Instant::now);
                    }
                }
                Some(Order::Cancel) => {
                    self.ears.cancel();
                    self.speaking = None;
                    self.unused = Instant::now();
                }
                None => {}
            }
            self.record();
        }
    }

    fn say(&self, event: DictationEvent) {
        lock(&self.on)(event);
    }

    fn start(&mut self, how: Listen) {
        // First of all: the model loads while the microphone opens, and they speak.
        self.ears.begin(how);
        if lock(&self.lost).take().is_some() {
            self.microphone = None;
        }
        if self.microphone.is_none()
            && let Err(error) = self.open()
        {
            self.ears.cancel();
            self.say(DictationEvent::Failed(format!("The microphone could not be opened: {error}")));
            return;
        }
        if !self.before.is_empty() {
            self.ears.audio(std::mem::take(&mut self.before));
        }
        let now = Instant::now();
        (self.fed, self.unused) = (now, now);
        self.speaking = Some(Speaking { since: now, done: None, zeros: Some(0), level_at: now });
        self.say(DictationEvent::Listening);
    }

    /// Opens the microphone: the one that was chosen, or else the system's.
    fn open(&mut self) -> Result<(), Error> {
        self.before.clear();
        *lock(&self.lost) = None;
        let open = |name: Option<&str>| {
            let lost = Arc::clone(&self.lost);
            audio::open_microphone(&self.io, name, move |why| *lock(&lost) = Some(why))
        };
        let device = match (open(self.name.as_deref()), &self.name) {
            // Unplugged: whoever speaks is better heard by another than not at all.
            (Err(_), Some(_)) => open(None)?,
            (device, _) => device?,
        };
        let resampler = Resampler::new(device.rate, RATE);
        self.microphone = Some(Open { _device: device, resampler });
        self.fed = Instant::now();
        Ok(())
    }

    /// Takes what the microphone heard, and does what time asks for.
    fn record(&mut self) {
        let Some(open) = &mut self.microphone else { return };
        let captured: Vec<i16> = lock(&self.io.capture).drain(..).collect();
        let mut sound = Vec::with_capacity(captured.len());
        open.resampler.process(&captured, &mut sound);
        let now = Instant::now();
        if !captured.is_empty() {
            self.fed = now;
        }
        let Some(speaking) = &mut self.speaking else {
            if now - self.unused > LINGER || lock(&self.lost).is_some() {
                self.microphone = None;
                self.before.clear();
                return;
            }
            self.before.extend_from_slice(&sound);
            let extra = self.before.len().saturating_sub(BEFORE);
            self.before.drain(..extra);
            return;
        };

        let loudness = rms(&sound);
        let mut events = Vec::new();
        if let Some(zeros) = &mut speaking.zeros {
            if sound.iter().all(|sample| *sample == 0) {
                let before = *zeros;
                *zeros += sound.len();
                if before < MUTED && *zeros >= MUTED {
                    events.push(DictationEvent::Muted);
                }
            } else {
                speaking.zeros = None;
            }
        }
        if !sound.is_empty() && now - speaking.level_at >= LEVELS {
            speaking.level_at = now;
            events.push(DictationEvent::Level(level(loudness)));
        }
        let stalled = now - self.fed > STALLED;
        let gone = lock(&self.lost).take().or_else(|| stalled.then(|| "it gives no sound any more".to_owned()));
        let too_long = now - speaking.since > LONGEST;
        let over = speaking.done.is_some_and(|done| {
            let passed = now - done;
            passed >= LONG_TAIL || passed >= TAIL && loudness < SPEAKING
        });
        if !sound.is_empty() {
            self.ears.audio(sound);
        }
        if let Some(why) = gone {
            self.microphone = None;
            // Another may be there: they go on speaking into it.
            if self.open().is_err() {
                self.finish();
                events.push(DictationEvent::Ended(format!("The microphone stopped: {why}.")));
            }
        } else if too_long {
            self.finish();
            events.push(DictationEvent::Ended("It stopped after half an hour.".to_owned()));
        } else if over {
            self.finish();
        }
        for event in events {
            self.say(event);
        }
    }

    /// They are done.
    fn finish(&mut self) {
        self.ears.end();
        self.speaking = None;
        self.unused = Instant::now();
    }
}

/// How loud a loudness looks, `0..=1`: what is twice as loud to the ear is a step further.
fn level(loudness: f32) -> f32 {
    let decibels = 20.0 * (loudness.max(1.0) / 32_768.0).log10();
    ((decibels + 58.0) / 44.0).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_level_goes_from_a_quiet_room_to_a_loud_voice() {
        assert_eq!(level(0.0), 0.0);
        assert!(level(30.0) < 0.05, "a room");
        assert!((0.3..0.8).contains(&level(1_000.0)), "a voice");
        assert_eq!(level(20_000.0), 1.0);
    }

    #[test]
    fn without_a_model_nothing_is_dictated() {
        let (sender, events) = mpsc::channel();
        let dictation = Dictation::new("nothing-there".into(), move |event| drop(sender.send(event))).unwrap();
        dictation.set_up(Setup::default());
        dictation.stop();
        dictation.cancel();
        assert!(events.recv_timeout(Duration::from_millis(200)).is_err(), "nothing happens by itself");
    }

    /// Listens for two seconds. What is heard depends on the room.
    #[test]
    #[ignore = "needs a microphone"]
    fn live_a_microphone_is_listened_to() {
        let (sender, events) = mpsc::channel();
        let dictation = Dictation::new("nothing-there".into(), move |event| drop(sender.send(event))).unwrap();
        dictation.set_up(Setup { model: Some(Model::default()), microphone: None });
        let started = Instant::now();
        dictation.start(Listen::default());
        let mut levels = 0;
        while started.elapsed() < Duration::from_secs(2) {
            match events.recv_timeout(Duration::from_millis(100)) {
                Ok(DictationEvent::Level(_)) => levels += 1,
                Ok(event) => println!("{event:?} after {:?}", started.elapsed()),
                Err(_) => {}
            }
        }
        assert!(levels > 20, "{levels}");
    }
}
