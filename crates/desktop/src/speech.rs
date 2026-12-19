//! Speaking to the app, as far as it needs threads, files and devices: the dictation and its engine, having
//! it tidied, the downloads of the models, and the keys, the paste and the pill of dictating in other
//! programs ([`crate::elsewhere`]). What to do when is the shell's to say (`shell/speech.rs`), by a [`Speak`];
//! what comes of it goes back as a [`SpeechEvent`].
//!
//! Nothing here exists until the user has a model to speak to: without one, no thread runs, no key is
//! watched and no device is opened.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use atroxabot_core::speech::store::{self, FetchError};
use atroxabot_core::speech::tidy::Tidier;
use atroxabot_core::speech::{DETECTOR, Paces, SPEECH_MODELS, SaidBefore, Speech, SpeechModel};
use atroxabot_core::{Config, Connection};
use atroxabot_voice::hear::{Listen, Model};
use atroxabot_voice::{Cue, Dictation, DictationEvent, Setup};
use winit::event_loop::EventLoopProxy;

use crate::app::WorkerEvent;
use crate::elsewhere::{Elsewhere, Pasted, Picture, Pressed, Quieter};
use crate::log;

/// How often a download says how far it is.
const SAID_EVERY: Duration = Duration::from_millis(120);

/// What the shell wants done about speaking.
#[derive(Debug)]
pub enum Speak {
    /// The user starts to speak. With `tidy`, somebody gets ready to tidy it: the connection, its model,
    /// and the names and words to spell right.
    Start {
        /// How they are listened to.
        listen: Listen,
        /// Who tidies it, if anyone.
        tidy: Option<Box<(Connection, String, Vec<String>)>>,
    },
    /// They are done.
    Stop,
    /// Forget what they say.
    Cancel,
    /// Load the model now.
    Wake,
    /// Have what was said tidied, by whoever got ready for it.
    Tidy {
        /// Which dictation it is of.
        take: u64,
        /// What was said.
        text: String,
    },
    /// Put a text where the user types, in whatever program that is; or only on the clipboard.
    Paste {
        /// The text.
        text: String,
        /// Type it there, rather than only copying it.
        paste: bool,
        /// A space after it, where the program does not say what stands before its cursor: the user's
        /// choice, or none for what is pasted once more.
        space: bool,
    },
    /// The user began to dictate into another program, which will be asked what stands before its cursor.
    Expect,
    /// Keep a dictation to be found again, for this many days.
    Keep(String, u32),
    /// Forget every dictation that was kept.
    ForgetKept,
    /// Keep how quick this computer is with the models that listened on it.
    Pace(Paces),
    /// A short sound.
    Cue(Cue),
    /// See which models, microphones and kept dictations there are.
    Look,
    /// Download a model, or go on with it.
    Fetch(&'static SpeechModel),
    /// Stop downloading one. What is there stays for when it goes on.
    Pause(&'static SpeechModel),
    /// Delete a model.
    Remove(&'static SpeechModel),
    /// Ask for the folder to keep the models in.
    PickFolder,
    /// Move the models from one folder to another.
    TakeAlong {
        /// Where they are.
        from: PathBuf,
        /// Where they go.
        to: PathBuf,
    },
    /// Have every key told to the app and to nobody else, for the user to choose those that dictate; or no
    /// more, with `false`.
    Choose(bool),
    /// Put the model away: a call hears with ears of its own, and one copy of a model in memory is enough.
    /// It is back when somebody next speaks.
    Rest,
}

/// What this program is to a graphics driver, which does its work for a speech model once for every
/// program that asks ([`Paces::ready`]): where it is, and its version, whose engine may be another.
#[must_use]
pub fn program() -> String {
    let path = std::env::current_exe().map(|path| path.display().to_string()).unwrap_or_default();
    format!("{} {path}", env!("CARGO_PKG_VERSION"))
}

/// The model `speech` hears with, as the engine is told of it, if it is on this computer.
#[must_use]
pub fn model_of(speech: &Speech) -> Option<Model> {
    let (_, file) = speech.model_in_use()?;
    Some(Model {
        file,
        detector: speech.models_folder().ok().and_then(|folder| store::installed(&folder, &DETECTOR)),
        processor: speech.processor,
        keep: (speech.keep > 0).then(|| u64::from(speech.keep) * 60),
    })
}

/// What is there for speaking.
#[derive(Debug, Clone, Default)]
pub struct Found {
    /// The models on this computer, by id.
    pub installed: Vec<&'static str>,
    /// How many bytes there are of those whose download was not finished.
    pub begun: HashMap<&'static str, u64>,
    /// The microphones, by name.
    pub microphones: Vec<String>,
    /// What was dictated before.
    pub said: SaidBefore,
    /// How quick this computer was with the models that listened on it.
    pub paces: Paces,
}

/// How a download goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetched {
    /// This many bytes are there.
    Bytes(u64),
    /// It is done.
    Done,
    /// The user stopped it.
    Paused,
    /// It did not work, and why.
    Failed(String),
}

/// What came of something to do with speaking.
#[derive(Debug)]
pub enum SpeechEvent {
    /// Something happened while the user dictates.
    Dictation(DictationEvent),
    /// What was said was tidied, or could not be.
    Tidied {
        /// Which dictation it is of.
        take: u64,
        /// The text, or what went wrong.
        result: Result<String, String>,
    },
    /// What is there for speaking.
    Found(Box<Found>),
    /// A download went on.
    Fetched(&'static str, Fetched),
    /// A model could not be deleted, or the models could not be moved.
    Problem(String),
    /// The models are in this folder now.
    Moved(PathBuf),
    /// The folder picker closed with this folder, if any.
    FolderPicked(Option<PathBuf>),
    /// The user pressed one of their dictation keys, and when: said by whoever watches them, so that how
    /// long they were held is never how long the app took to hear of it.
    Keys(Pressed, Instant),
    /// What came of putting a text where the user types.
    Pasted(Result<Pasted, String>),
}

/// The part of speaking that lives in the app.
pub struct Voice {
    proxy: EventLoopProxy<WorkerEvent>,
    dictation: Option<Dictation>,
    /// What everything here was set up for, to see when that changes.
    made_for: Option<(Speech, String)>,
    /// Whoever got ready to tidy what is being said waits for it here.
    tidier: Option<Sender<(u64, String)>>,
    /// The downloads, by the model's id, with what stops each.
    fetching: HashMap<&'static str, Arc<AtomicBool>>,
    elsewhere: Option<Elsewhere>,
    /// What lowers the other programs' sound while the user speaks.
    quieter: Quieter,
}

impl Voice {
    /// Nothing, yet.
    #[must_use]
    pub fn new(proxy: EventLoopProxy<WorkerEvent>) -> Self {
        Self {
            proxy,
            dictation: None,
            made_for: None,
            tidier: None,
            fetching: HashMap::new(),
            elsewhere: None,
            quieter: Quieter::default(),
        }
    }

    /// Something to say what happened with, from any thread.
    fn teller(&self) -> impl Fn(SpeechEvent) + Clone + Send + 'static {
        let proxy = self.proxy.clone();
        // Fails only if the event loop is gone, i.e. the app is exiting.
        move |event| drop(proxy.send_event(WorkerEvent::Speech(event)))
    }

    /// Runs `job` on a thread of its own.
    fn spawn(job: impl FnOnce() + Send + 'static) {
        if let Err(e) = std::thread::Builder::new().name("atroxabot-speech".into()).spawn(job) {
            log::error(format!("cannot spawn a thread for speech: {e}"));
        }
    }

    /// Goes by the settings as they are now. `anew` also when they did not change: a model was downloaded or
    /// deleted.
    pub fn follow(&mut self, config: &Config, anew: bool) {
        let wanted = (&config.speech, &config.voice.input_device);
        if !anew && self.made_for.as_ref().is_some_and(|(speech, device)| (speech, device) == wanted) {
            return;
        }
        self.made_for = Some((config.speech.clone(), config.voice.input_device.clone()));
        let speech = &config.speech;
        let model = model_of(speech);
        let on = model.is_some();
        if on {
            // What an app that ended badly left lowered comes back with the first that can speak again.
            self.quieter.mend();
        }
        if on && self.dictation.is_none() {
            let tell = self.teller();
            let made = std::env::current_exe().map_err(|e| e.to_string()).and_then(|program| {
                Dictation::new(program, move |event| tell(SpeechEvent::Dictation(event))).map_err(|e| e.to_string())
            });
            self.dictation = made.inspect_err(|e| log::error(format!("cannot listen: {e}"))).ok();
        }
        if let Some(dictation) = &self.dictation {
            let microphone = Some(config.voice.input_device.clone()).filter(|name| !name.is_empty());
            dictation.set_up(Setup { model, microphone });
        }
        if !on {
            // Nothing listens any more, and nothing is kept for it.
            self.dictation = None;
        }
        self.watch(on.then_some(speech));
    }

    /// Watches the user's keys in other programs, while there are any. On Linux also while there are none
    /// and a model hears: a desktop that lets no program watch the keys tells the app with a command
    /// instead (`atroxabot --dictate`), which has to find it listening.
    fn watch(&mut self, speech: Option<&Speech>) {
        let keys = speech.map(|speech| (speech.shortcut.as_str(), speech.again.as_str())).unwrap_or_default();
        let wanted = keys != ("", "") || (cfg!(target_os = "linux") && speech.is_some());
        if !wanted && self.elsewhere.is_none() {
            return;
        }
        self.elsewhere().watch(keys.0, keys.1);
        if !wanted {
            self.elsewhere = None;
        }
    }

    fn elsewhere(&mut self) -> &Elsewhere {
        let tell = self.teller();
        let heard = move |pressed| tell(SpeechEvent::Keys(pressed, Instant::now()));
        self.elsewhere.get_or_insert_with(|| Elsewhere::new(heard))
    }

    /// Shows `picture` over every program, or takes it away.
    pub fn show(&self, picture: Option<Picture>) {
        if let Some(elsewhere) = &self.elsewhere {
            elsewhere.show(picture);
        }
    }

    /// Esc is taken from the other programs while a dictation into one of them goes on: it forgets that.
    pub fn take_escape(&self, on: bool) {
        if let Some(elsewhere) = &self.elsewhere {
            elsewhere.take_escape(on);
        }
    }

    /// The user speaks, or no more: while they do, what other programs play is lowered, or with `pause`
    /// paused where it can be.
    pub fn quiet(&mut self, speaking: Option<bool>) {
        match speaking {
            Some(pause) => self.quieter.begin(pause),
            None => self.quieter.end(),
        }
    }

    /// The user dictates, or no more: whoever watches the keys tells of another program that writes
    /// meanwhile.
    pub fn dictating(&self, on: bool) {
        if let Some(elsewhere) = &self.elsewhere {
            elsewhere.dictating(on);
        }
    }

    /// Whether dictating in other programs works here, and if not, why.
    #[must_use]
    pub fn trouble(&self) -> Option<String> {
        self.elsewhere.as_ref().and_then(Elsewhere::trouble)
    }

    /// Does what the shell asks.
    pub fn run(&mut self, asked: Speak, config: &Config) {
        // Put away for a call: it is back as soon as somebody speaks.
        if self.made_for.is_none() && matches!(asked, Speak::Start { .. } | Speak::Wake) {
            self.follow(config, true);
        }
        let tell = self.teller();
        match asked {
            Speak::Rest => {
                if let Some(dictation) = &self.dictation {
                    dictation.set_up(Setup { model: None, microphone: None });
                }
                self.made_for = None;
            }
            Speak::Start { listen, tidy } => {
                let Some(dictation) = &self.dictation else {
                    tell(SpeechEvent::Dictation(DictationEvent::Failed("No speech model is ready.".to_owned())));
                    return;
                };
                dictation.start(listen);
                self.tidier = tidy.map(|tidy| Self::get_ready(*tidy, tell));
            }
            Speak::Stop => {
                if let Some(dictation) = &self.dictation {
                    dictation.stop();
                }
            }
            Speak::Cancel => {
                self.tidier = None;
                if let Some(dictation) = &self.dictation {
                    dictation.cancel();
                }
            }
            Speak::Wake => {
                if let Some(dictation) = &self.dictation {
                    dictation.wake();
                }
            }
            Speak::Tidy { take, text } => {
                let handed = self.tidier.take().is_some_and(|tidier| tidier.send((take, text)).is_ok());
                if !handed {
                    tell(SpeechEvent::Tidied { take, result: Err("Nobody is there to tidy it.".to_owned()) });
                }
            }
            Speak::Expect => crate::elsewhere::expect_words(),
            Speak::Paste { text, paste, space } => {
                let how = Speech { space, ..config.speech.clone() };
                Self::spawn(move || tell(SpeechEvent::Pasted(crate::elsewhere::paste(&text, paste, &how))));
            }
            Speak::Keep(text, days) => Self::spawn(move || {
                let mut said = SaidBefore::load();
                said.add(&text, days);
                if let Err(e) = said.save() {
                    log::error(format!("what was dictated could not be kept: {e}"));
                }
            }),
            Speak::Pace(paces) => Self::spawn(move || {
                if let Err(e) = paces.save() {
                    log::error(format!("how quick a speech model is here could not be kept: {e}"));
                }
            }),
            Speak::ForgetKept => Self::spawn(move || {
                if let Err(e) = SaidBefore::default().save() {
                    tell(SpeechEvent::Problem(format!("What you dictated could not be deleted: {e}")));
                }
            }),
            Speak::Cue(cue) => atroxabot_voice::play(cue, &config.voice.output_device),
            Speak::Look => self.look(&config.speech),
            Speak::Fetch(model) => self.fetch(model, &config.speech),
            Speak::Pause(model) => {
                if let Some(stop) = self.fetching.get(model.id) {
                    stop.store(true, Ordering::Relaxed);
                }
            }
            Speak::Remove(model) => {
                let Ok(folder) = config.speech.models_folder() else { return };
                // The engine has its file open while it is loaded: it lets go of it first.
                if self.made_for.as_ref().is_some_and(|(speech, _)| speech.model == model.id) {
                    self.dictation = None;
                    self.made_for = None;
                }
                let look = self.looker(&config.speech);
                Self::spawn(move || {
                    if let Err(why) = patiently(|| store::remove(&folder, model)) {
                        tell(SpeechEvent::Problem(format!("{} could not be deleted: {why}", model.name)));
                    }
                    look();
                });
            }
            Speak::PickFolder => {
                Self::spawn(move || match crate::platform::pick_folder("Choose the folder to keep speech models in") {
                    Ok(folder) => tell(SpeechEvent::FolderPicked(folder)),
                    Err(e) => tell(SpeechEvent::Problem(format!("Could not open the folder picker: {e}"))),
                });
            }
            Speak::TakeAlong { from, to } => {
                (self.dictation, self.made_for) = (None, None);
                Self::spawn(move || match patiently(|| store::take_along(&from, &to)) {
                    Ok(_) => tell(SpeechEvent::Moved(to)),
                    Err(why) => tell(SpeechEvent::Problem(format!("The models could not be moved: {why}"))),
                });
            }
            Speak::Choose(on) => {
                if on || self.elsewhere.is_some() {
                    self.elsewhere().choose(on);
                }
                // What was only there to choose the keys goes again.
                if !on {
                    self.watch(config.speech.model_in_use().is_some().then_some(&config.speech));
                }
            }
        }
    }

    /// Has somebody ready to tidy what is being said: an account's program starts while the user speaks. They
    /// wait for the words, and leave when there will be none.
    fn get_ready(
        (connection, model, words): (Connection, String, Vec<String>),
        tell: impl Fn(SpeechEvent) + Send + 'static,
    ) -> Sender<(u64, String)> {
        let (words_to, said) = mpsc::channel::<(u64, String)>();
        Self::spawn(move || {
            let tidier = Tidier::new(&connection, &model, "low", &words);
            match (said.recv(), tidier) {
                (Ok((take, text)), Ok(tidier)) => tell(SpeechEvent::Tidied { take, result: tidier.tidy(&text) }),
                (Ok((take, _)), Err(why)) => tell(SpeechEvent::Tidied { take, result: Err(why) }),
                (Err(_), Ok(tidier)) => tidier.close(),
                (Err(_), Err(_)) => {}
            }
        });
        words_to
    }

    /// Something that looks at what is there and tells it.
    fn looker(&self, speech: &Speech) -> impl FnOnce() + Send + 'static {
        let (tell, folder) = (self.teller(), speech.models_folder());
        move || {
            let folder = folder.unwrap_or_default();
            let begun = |model: &SpeechModel| Some(store::begun(&folder, model)).filter(|bytes| *bytes > 0);
            tell(SpeechEvent::Found(Box::new(Found {
                installed: store::all_installed(&folder),
                begun: SPEECH_MODELS.iter().filter_map(|model| Some((model.id, begun(model)?))).collect(),
                microphones: atroxabot_voice::input_devices().into_iter().map(|device| device.name).collect(),
                said: SaidBefore::load(),
                paces: Paces::load(),
            })));
        }
    }

    fn look(&self, speech: &Speech) {
        Self::spawn(self.looker(speech));
    }

    fn fetch(&mut self, model: &'static SpeechModel, speech: &Speech) {
        let Ok(folder) = speech.models_folder() else { return };
        let running = self.fetching.get(model.id).is_some_and(|stop| Arc::strong_count(stop) > 1);
        if running {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.fetching.insert(model.id, Arc::clone(&stop));
        let tell = self.teller();
        Self::spawn(move || {
            let mut said_at: Option<Instant> = None;
            let result = store::fetch(&folder, model, &stop, &mut |bytes| {
                if said_at.is_none_or(|at| at.elapsed() >= SAID_EVERY) {
                    said_at = Some(Instant::now());
                    tell(SpeechEvent::Fetched(model.id, Fetched::Bytes(bytes)));
                }
            });
            drop(stop);
            let how = match result {
                Ok(()) => Fetched::Done,
                Err(FetchError::Stopped) => Fetched::Paused,
                Err(FetchError::Failed(why)) => Fetched::Failed(why),
            };
            tell(SpeechEvent::Fetched(model.id, how));
        });
    }
}

/// Tries `job` for a while: a file an engine just let go of is still held for a moment.
fn patiently<T>(job: impl Fn() -> std::io::Result<T>) -> std::io::Result<T> {
    for _ in 0..20 {
        if let Ok(done) = job() {
            return Ok(done);
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    job()
}
