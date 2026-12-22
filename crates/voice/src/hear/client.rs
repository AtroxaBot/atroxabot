//! The app's side of hearing: it keeps the process that hears, and tells it who speaks.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{ARGUMENT, Listen, Model, RATE, wire};
use crate::Error;
use crate::audio::lock;

/// A model that takes longer than this to be ready will not be. (The first time, a graphics driver makes
/// its shaders, which takes a while.)
const LOADING: Duration = Duration::from_secs(180);
/// A model that takes longer than this to say what it heard, once everything was said, is stuck.
const HEARING: Duration = Duration::from_secs(180);
/// The longest recording kept to be heard again should the engine fall over: ten minutes.
const KEPT: usize = RATE as usize * 600;

/// What became of what the app asked, on a thread of [`Ears`]'s own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    /// The model is being loaded.
    Loading,
    /// The model is loaded, and listens.
    Ready {
        /// What it runs on, by name.
        device: String,
        /// That is a graphics card, rather than the processor.
        graphics: bool,
        /// It says what it hears while somebody speaks.
        live: bool,
        /// Milliseconds it took to hear eight seconds, on this computer; 0 when that was not found out.
        pace: u32,
    },
    /// What was said so far.
    Partial {
        /// Whose words these are: what [`Ears::begin`] returned.
        id: u64,
        /// What will not change any more.
        sure: String,
        /// What follows it, as it sounds now.
        guess: String,
    },
    /// What was said; empty when nothing was.
    Done {
        /// Whose words these are.
        id: u64,
        /// The words.
        text: String,
        /// Milliseconds eight seconds of speech take on this computer, going by these words; 0 when they
        /// were too few to tell.
        pace: u32,
    },
    /// It did not work.
    Failed {
        /// Whose words are lost; `None` when the model could not be loaded and nobody spoke.
        id: Option<u64>,
        /// Why.
        why: String,
    },
    /// The model was put away, as it was not needed for a while.
    Asleep,
}

enum Order {
    /// Hear with this model from now on, or with none.
    Use(Option<Model>),
    /// Be ready: somebody is about to speak.
    Wake,
    Begin(u64, Listen),
    Audio(Vec<i16>),
    End,
    Cancel,
    /// The process with this number said something.
    Said(u64, u8, Vec<u8>),
    /// The process with this number ended; what it wrote last about itself.
    Gone(u64, String),
    /// Nobody listens any more: the process and the thread that looks after it end.
    Quit,
}

/// Hears on this computer. One utterance at a time; dropping it ends the process.
pub struct Ears {
    orders: Sender<Order>,
    next: u64,
}

impl std::fmt::Debug for Ears {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ears").finish_non_exhaustive()
    }
}

impl Ears {
    /// Ears that start `program` (the app itself) to hear. Nothing is started, and nothing heard, before
    /// [`Ears::hear_with`] names a model and somebody speaks. `on` is told what is heard, on a thread of its own.
    ///
    /// # Errors
    /// The thread that looks after the process could not be started.
    pub fn new(program: PathBuf, on: impl FnMut(Heard) + Send + 'static) -> Result<Self, Error> {
        let (orders, received) = mpsc::channel();
        let keeper = Keeper {
            program,
            orders: orders.clone(),
            on: Box::new(on),
            model: None,
            engine: None,
            number: 0,
            speaking: None,
            no_card: false,
            used: Instant::now(),
        };
        thread::Builder::new()
            .name("atroxabot-hear".into())
            .spawn(move || keeper.run(&received))
            .map_err(Error::Thread)?;
        Ok(Self { orders, next: 1 })
    }

    fn send(&self, order: Order) {
        // The thread lives as long as this does.
        let _ = self.orders.send(order);
    }

    /// Hears with `model` from now on. The one in use is put away when it is another; `None` puts it away.
    pub fn hear_with(&self, model: Option<Model>) {
        self.send(Order::Use(model));
    }

    /// Loads the model now, so that the first words need not wait for it.
    pub fn wake(&self) {
        self.send(Order::Wake);
    }

    /// Somebody begins to speak: [`Ears::audio`] is theirs until [`Ears::end`] or [`Ears::cancel`]. Returns
    /// the number what is heard of them is told under. Whoever was still being listened to is forgotten.
    pub fn begin(&mut self, how: Listen) -> u64 {
        let id = self.next;
        self.next += 1;
        self.send(Order::Begin(id, how));
        id
    }

    /// More of what they say, 16 kHz mono ([`RATE`]).
    pub fn audio(&self, samples: Vec<i16>) {
        self.send(Order::Audio(samples));
    }

    /// They are done: [`Heard::Done`] follows.
    pub fn end(&self) {
        self.send(Order::End);
    }

    /// Forget what they said: nothing follows.
    pub fn cancel(&self) {
        self.send(Order::Cancel);
    }
}

impl Drop for Ears {
    fn drop(&mut self) {
        self.send(Order::Quit);
    }
}

/// A running process that hears.
struct Engine {
    child: Child,
    input: ChildStdin,
    started: Instant,
    ready: bool,
}

/// Who is being listened to, with all they said: what a new process is told when one fell over.
struct Speaking {
    id: u64,
    how: Listen,
    said: Vec<i16>,
    ended: bool,
    /// A process fell over them already.
    again: bool,
}

/// The thread that looks after the process.
struct Keeper {
    program: PathBuf,
    orders: Sender<Order>,
    on: Box<dyn FnMut(Heard) + Send>,
    model: Option<Model>,
    engine: Option<Engine>,
    /// Counts the processes, so that what an earlier one still says is known for it.
    number: u64,
    speaking: Option<Speaking>,
    /// The graphics card failed: this run of the app does without.
    no_card: bool,
    /// When the model was last needed.
    used: Instant,
}

impl Keeper {
    fn run(mut self, orders: &Receiver<Order>) {
        loop {
            let order = match self.patience() {
                Some(patience) => match orders.recv_timeout(patience) {
                    Ok(order) => order,
                    Err(RecvTimeoutError::Timeout) => {
                        self.tired();
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                },
                // This thread holds a sender itself: it ends when it is told to.
                None => match orders.recv() {
                    Ok(order) => order,
                    Err(_) => break,
                },
            };
            match order {
                Order::Quit => {
                    self.put_away();
                    break;
                }
                Order::Use(None) => {
                    self.model = None;
                    self.put_away();
                    self.lost("no speech model is chosen");
                }
                Order::Use(Some(model)) => {
                    if self.model.as_ref().is_some_and(|known| {
                        (&known.file, &known.detector, known.processor)
                            != (&model.file, &model.detector, model.processor)
                    }) {
                        // Only words that were being said are lost: that a model makes way for another is no failure.
                        self.model = None;
                        self.put_away();
                        self.no_card = false;
                        self.lost("the speech model was changed");
                    }
                    self.model = Some(model);
                }
                Order::Wake => {
                    self.used = Instant::now();
                    self.start();
                }
                Order::Begin(id, how) => {
                    self.forget();
                    self.used = Instant::now();
                    let begin = begin_message(id, &how);
                    self.speaking = Some(Speaking { id, how, said: Vec::new(), ended: false, again: false });
                    // A process started now is told of them as it starts.
                    if self.engine.is_some() {
                        self.tell(wire::BEGIN, &begin);
                    } else {
                        self.start();
                    }
                }
                Order::Audio(samples) => {
                    let Some(speaking) = self.speaking.as_mut().filter(|speaking| !speaking.ended) else { continue };
                    if speaking.said.len() < KEPT {
                        speaking.said.extend_from_slice(&samples);
                    }
                    self.used = Instant::now();
                    self.tell(wire::AUDIO, &bytes(&samples));
                }
                Order::End => {
                    if let Some(speaking) = self.speaking.as_mut().filter(|speaking| !speaking.ended) {
                        speaking.ended = true;
                        self.used = Instant::now();
                        self.tell(wire::END, &[]);
                    }
                }
                Order::Cancel => self.forget(),
                Order::Said(number, kind, body) if number == self.number => self.said(kind, &body),
                Order::Gone(number, why) if number == self.number => self.gone(&why),
                Order::Said(..) | Order::Gone(..) => {}
            }
        }
        self.put_away();
    }

    /// How long to wait for the next order at most: until the model is put away, or given up on.
    fn patience(&self) -> Option<Duration> {
        let engine = self.engine.as_ref()?;
        if !engine.ready {
            return Some(LOADING.saturating_sub(engine.started.elapsed()));
        }
        if let Some(speaking) = &self.speaking {
            return speaking.ended.then(|| HEARING.saturating_sub(self.used.elapsed()));
        }
        let keep = self.model.as_ref()?.keep?;
        Some(Duration::from_secs(keep).saturating_sub(self.used.elapsed()).max(Duration::from_millis(50)))
    }

    /// Nothing came in time.
    fn tired(&mut self) {
        let Some(engine) = &self.engine else { return };
        if engine.ready && self.speaking.is_some() {
            if self.used.elapsed() >= HEARING {
                self.gone("the model does not answer");
            }
        } else if engine.ready {
            if self.patience().is_some_and(|left| left <= Duration::from_millis(50)) {
                self.put_away();
                (self.on)(Heard::Asleep);
            }
        } else if engine.started.elapsed() >= LOADING {
            self.gone("the model took too long to load");
        }
    }

    /// Sends the process a message. One that cannot be sent has ended, which its reader tells of.
    fn tell(&mut self, kind: u8, body: &[u8]) {
        if let Some(engine) = &mut self.engine {
            let _ = wire::write(&mut engine.input, kind, body);
        }
    }

    /// Starts the process unless one runs, and tells it who is speaking.
    fn start(&mut self) {
        if self.engine.is_some() {
            return;
        }
        let Some(model) = self.model.clone() else {
            self.lost("no speech model is chosen");
            return;
        };
        self.number += 1;
        match launch(&self.program, self.number, &self.orders) {
            Ok(engine) => self.engine = Some(engine),
            Err(e) => {
                self.lost(&format!("the process that listens could not be started: {e}"));
                return;
            }
        }
        (self.on)(Heard::Loading);
        let load = json!({
            "file": model.file,
            "detector": model.detector,
            "processor": model.processor || self.no_card,
        });
        self.tell(wire::LOAD, load.to_string().as_bytes());
        if let Some(speaking) = self.speaking.take() {
            self.tell(wire::BEGIN, &begin_message(speaking.id, &speaking.how));
            self.tell(wire::AUDIO, &bytes(&speaking.said));
            if speaking.ended {
                self.tell(wire::END, &[]);
            }
            self.speaking = Some(speaking);
        }
    }

    /// Ends the process. What it still says is dropped.
    fn put_away(&mut self) {
        self.number += 1;
        if let Some(mut engine) = self.engine.take() {
            let _ = engine.child.kill();
            let _ = engine.child.wait();
        }
    }

    /// Forgets who was speaking.
    fn forget(&mut self) {
        if self.speaking.take().is_some() {
            self.tell(wire::CANCEL, &[]);
        }
    }

    /// Nothing will come of who is speaking, or of the model asked for.
    fn lost(&mut self, why: &str) {
        let id = self.speaking.take().map(|speaking| speaking.id);
        if id.is_some() || self.model.is_some() {
            (self.on)(Heard::Failed { id, why: why.to_owned() });
        }
    }

    fn said(&mut self, kind: u8, body: &[u8]) {
        let value: Value = serde_json::from_slice(body).unwrap_or_default();
        let text = |key: &str| value.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
        let flag = |key: &str| value.get(key).and_then(Value::as_bool).unwrap_or_default();
        let pace = |key: &str| {
            let ms = value.get(key).and_then(Value::as_u64).unwrap_or_default();
            u32::try_from(ms).unwrap_or(u32::MAX)
        };
        let id = value.get("id").and_then(Value::as_u64).unwrap_or_default();
        let theirs = self.speaking.as_ref().is_some_and(|speaking| speaking.id == id);
        self.used = Instant::now();
        match kind {
            wire::READY => {
                if let Some(engine) = &mut self.engine {
                    engine.ready = true;
                }
                let (device, pace) = (text("device"), pace("pace"));
                (self.on)(Heard::Ready { device, graphics: flag("graphics"), live: flag("live"), pace });
            }
            wire::PARTIAL if theirs => (self.on)(Heard::Partial { id, sure: text("sure"), guess: text("guess") }),
            wire::DONE if theirs => {
                self.speaking = None;
                (self.on)(Heard::Done { id, text: text("text"), pace: pace("pace") });
            }
            // The model could not be loaded, or the engine failed on what was said: it is asked once more,
            // without the graphics card.
            wire::FAILED if theirs || id == 0 => self.gone(&text("why")),
            _ => {}
        }
    }

    /// The process ended, or is of no use: another one takes over, without the graphics card, unless that
    /// was tried.
    fn gone(&mut self, why: &str) {
        let loading = self.engine.as_ref().is_some_and(|engine| !engine.ready);
        self.put_away();
        let card = !self.no_card && self.model.as_ref().is_some_and(|model| !model.processor);
        let tried = self.speaking.as_ref().is_some_and(|speaking| speaking.again);
        if card && !tried && (loading || self.speaking.is_some()) {
            self.no_card = true;
            if let Some(speaking) = &mut self.speaking {
                speaking.again = true;
            }
            self.start();
        } else if loading || self.speaking.is_some() {
            self.lost(if why.is_empty() { "the engine stopped" } else { why });
        }
    }
}

fn begin_message(id: u64, how: &Listen) -> Vec<u8> {
    json!({ "id": id, "language": how.language, "words": how.words, "live": how.live }).to_string().into_bytes()
}

fn bytes(samples: &[i16]) -> Vec<u8> {
    samples.iter().flat_map(|sample| sample.to_le_bytes()).collect()
}

/// Starts `program` as the process that hears, number `number`; what it says goes to `orders`.
fn launch(program: &PathBuf, number: u64, orders: &Sender<Order>) -> std::io::Result<Engine> {
    let mut command = Command::new(program);
    command.arg(ARGUMENT).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// No console window of its own.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn()?;
    let (Some(input), Some(mut output), Some(errors)) = (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        let _ = child.kill();
        return Err(std::io::Error::other("it has no pipes"));
    };
    // The last lines it wrote of its own trouble: what to say when it falls over.
    let last: Arc<Mutex<VecDeque<String>>> = Arc::default();
    let lines = Arc::clone(&last);
    let told = thread::Builder::new().name("atroxabot-hear-errors".into()).spawn(move || {
        for line in BufReader::new(errors).split(b'\n').map_while(Result::ok) {
            let line = String::from_utf8_lossy(&line).trim().chars().take(300).collect::<String>();
            if !line.is_empty() {
                let mut last = lock(&lines);
                last.push_back(line);
                if last.len() > 4 {
                    last.pop_front();
                }
            }
        }
    });
    let orders = orders.clone();
    let reading = thread::Builder::new().name("atroxabot-hear-said".into()).spawn(move || {
        while let Ok(Some((kind, body))) = wire::read(&mut output) {
            if orders.send(Order::Said(number, kind, body)).is_err() {
                return;
            }
        }
        if let Ok(told) = told {
            let _ = told.join();
        }
        let why = lock(&last).iter().cloned().collect::<Vec<_>>().join(" ");
        let _ = orders.send(Order::Gone(number, why));
    });
    if let Err(e) = reading {
        let _ = child.kill();
        return Err(e);
    }
    Ok(Engine { child, input, started: Instant::now(), ready: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choosing_another_model_fails_nothing_unless_somebody_speaks() {
        let (told, heard) = mpsc::channel();
        // No such program: whatever starts the engine fails, and says so.
        let ears = |told: mpsc::Sender<Heard>| Ears::new("no-such-program".into(), move |heard| drop(told.send(heard)));
        let model = |file: &str| Some(Model { file: file.into(), detector: None, processor: false, keep: None });
        let quiet = ears(told.clone()).expect("a thread");
        quiet.hear_with(model("one"));
        quiet.hear_with(model("two"));
        quiet.hear_with(None);
        drop(quiet);
        drop(told);
        assert!(heard.iter().next().is_none(), "nobody spoke, and nothing went wrong");
    }
}
