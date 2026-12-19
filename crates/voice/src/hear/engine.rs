//! The process that hears: it loads one model, and writes down what it is sent.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use transcribe_cpp::{
    Backend, BackendMask, CancelToken, DeviceType, ExtSlot, Feature, Model, ModelOptions, ParakeetStreamOptions,
    RunOptions, Session, SessionOptions, StreamExtension, StreamOptions, VadSession, sys,
};

use super::clip::{self, Pauses, RATE};
use super::wire;

/// What a model is given at least: some drop the only word of a shorter clip.
const SHORTEST: usize = RATE * 3 / 2;
/// The silence after what was said, without which a model may keep its last word to itself.
const AFTER: usize = RATE * 4 / 10;
/// A stream is fed this much at a time at least.
const FEED: usize = RATE * 16 / 100;
/// What is being said is heard again each time this much was added, at most.
const AGAIN: usize = RATE / 2;
/// A long recording is heard in parts of about this length while it goes on, so that as little is left to do
/// when it ends as after a short one.
const PART: usize = RATE * 28;
/// Eight seconds heard in less than this: what is being said can be heard again and again, which shows
/// words sooner than a stream does, and better ones.
const QUICK: Duration = Duration::from_millis(250);
/// Eight seconds heard in less than this: words can show while somebody speaks, if only now and then.
const STEADY: Duration = Duration::from_millis(1500);
/// What was said says how quick the model is with speech when it is this long at least.
const TELLING: usize = RATE * 4;
/// What was streamed is heard once more if that takes no longer than this.
const ONCE_MORE: Duration = Duration::from_millis(1200);
/// A graphics card that had nothing to do for this long is woken before it hears.
const ASLEEP: Duration = Duration::from_secs(4);

/// What the app asks.
enum Message {
    Load { file: PathBuf, detector: Option<PathBuf>, processor: bool },
    Begin(Begin),
    Audio(Vec<f32>),
    End,
    Cancel,
}

struct Begin {
    id: u64,
    language: String,
    words: Vec<String>,
    live: bool,
}

type Failure = Box<dyn std::error::Error>;

/// Is the process that hears, until the app closes its end: call it first thing when the program was
/// started with [`ARGUMENT`](super::ARGUMENT).
pub fn serve() -> ExitCode {
    quiet_crashes();
    transcribe_cpp::disable_logging();
    let cancel = CancelToken::new();
    let guessing = Arc::new(AtomicBool::new(false));
    let (sender, messages) = mpsc::channel();
    let (stop, only_guessing) = (cancel.clone(), Arc::clone(&guessing));
    let reading = thread::Builder::new().name("atroxabot-hear-read".into()).spawn(move || {
        let mut input = io::stdin().lock();
        while let Ok(Some((kind, body))) = wire::read(&mut input) {
            let Some(message) = understand(kind, &body) else { continue };
            // What was said so far need not be heard once they are done: all of it is heard next.
            let over = matches!(message, Message::End) && only_guessing.load(Ordering::SeqCst);
            if over || matches!(message, Message::Cancel) {
                stop.cancel();
            }
            if sender.send(message).is_err() {
                break;
            }
        }
        // The app is gone, or done with this process: whatever the engine does, nobody waits for it.
        std::process::exit(0);
    });
    if reading.is_err() {
        return ExitCode::FAILURE;
    }
    let mut engine = None;
    let mut output = io::stdout().lock();
    while let Ok(message) = messages.recv() {
        let said = match message {
            Message::Load { file, detector, processor } => {
                match Engine::load(&file, detector.as_deref(), processor, &cancel) {
                    Ok(mut loaded) => {
                        loaded.guessing = Arc::clone(&guessing);
                        let live = !matches!(loaded.live, Live::No);
                        // How long eight seconds took it, where that was found out.
                        let pace = Some(loaded.pace).filter(|pace| *pace != Duration::MAX);
                        let pace = pace.map(|pace| u32::try_from(pace.as_millis()).unwrap_or(u32::MAX).max(1));
                        let about =
                            json!({ "device": loaded.device, "graphics": loaded.graphics, "live": live, "pace": pace });
                        engine = Some(loaded);
                        wire::write(&mut output, wire::READY, about.to_string().as_bytes())
                    }
                    Err(e) => fail(&mut output, 0, &e.to_string()),
                }
            }
            Message::Begin(begin) => {
                let id = begin.id;
                match &mut engine {
                    Some(engine) => match engine.listen(&begin, &messages, &mut output) {
                        Ok(Some(text)) => {
                            let done = json!({ "id": id, "text": text, "pace": engine.spoken_pace() });
                            wire::write(&mut output, wire::DONE, done.to_string().as_bytes())
                        }
                        Ok(None) => {
                            cancel.reset();
                            Ok(())
                        }
                        Err(e) => fail(&mut output, id, &e.to_string()),
                    },
                    None => fail(&mut output, id, "no model is loaded"),
                }
            }
            Message::Cancel => {
                cancel.reset();
                Ok(())
            }
            // The rest of something that failed or was cancelled.
            Message::Audio(_) | Message::End => Ok(()),
        };
        if said.is_err() {
            break;
        }
    }
    ExitCode::SUCCESS
}

fn fail(output: &mut impl Write, id: u64, why: &str) -> io::Result<()> {
    wire::write(output, wire::FAILED, json!({ "id": id, "why": why }).to_string().as_bytes())
}

/// A crash of the engine is the app's to tell of: no window of the system's for it.
fn quiet_crashes() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn SetErrorMode(mode: u32) -> u32;
        }
        // No box for a failed start, a crash or a missing disk.
        // SAFETY: a plain setting of this process.
        unsafe { SetErrorMode(0x1 | 0x2 | 0x8000) };
    }
}

fn understand(kind: u8, body: &[u8]) -> Option<Message> {
    let read = || serde_json::from_slice::<Value>(body).ok();
    let text = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
    let flag = |value: &Value, key: &str| value.get(key).and_then(Value::as_bool).unwrap_or_default();
    Some(match kind {
        wire::LOAD => {
            let value = read()?;
            Message::Load {
                file: text(&value, "file").into(),
                detector: Some(text(&value, "detector")).filter(|file| !file.is_empty()).map(PathBuf::from),
                processor: flag(&value, "processor"),
            }
        }
        wire::BEGIN => {
            let value = read()?;
            let words = value.get("words").and_then(Value::as_array).into_iter().flatten();
            Message::Begin(Begin {
                id: value.get("id").and_then(Value::as_u64).unwrap_or_default(),
                language: text(&value, "language"),
                words: words.filter_map(Value::as_str).map(str::to_owned).collect(),
                live: flag(&value, "live"),
            })
        }
        wire::AUDIO => {
            let samples = body.as_chunks::<2>().0;
            Message::Audio(samples.iter().map(|bytes| f32::from(i16::from_le_bytes(*bytes)) / 32_768.0).collect())
        }
        wire::END => Message::End,
        wire::CANCEL => Message::Cancel,
        _ => return None,
    })
}

/// A loaded model, ready to listen.
struct Engine {
    session: Session,
    /// Tells speech from anything else, and the samples it takes at a time.
    detector: Option<(VadSession, usize)>,
    /// How it says what it hears while one talks.
    live: Live,
    /// What eight seconds of sound take it.
    pace: Duration,
    /// How long the last words took once their speaker stopped, and how many samples of them that was.
    spoke: Option<(Duration, usize)>,
    /// Stops what it is doing.
    cancel: CancelToken,
    /// What it hears now is only to show words early: no use once they are done.
    guessing: Arc<AtomicBool>,
    /// The longest clip it is given at once.
    most: usize,
    /// How it takes words to expect.
    words: Words,
    /// The languages it can be told are spoken, by the names it has for them.
    languages: Vec<String>,
    /// What it runs on, by name.
    device: String,
    /// It runs on a graphics card.
    graphics: bool,
    last: Instant,
}

/// How a model says what it hears while somebody talks.
#[derive(Debug)]
enum Live {
    /// It does not: this computer is not fast enough for it.
    No,
    /// It hears what was said again and again.
    Again,
    /// It was made to write along.
    Stream(StreamOptions),
}

/// How a model is told which names and words to expect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Words {
    /// As a list of at most so many, which it reads before it listens.
    Listed(usize),
    /// As a list of at most so many that it leans towards while it writes: one it has begun, it finishes
    /// ([`leant`]).
    Leant(usize),
    /// In the text it is told came before.
    Prompt,
    Ignored,
}

impl Engine {
    fn load(file: &Path, detector: Option<&Path>, processor: bool, cancel: &CancelToken) -> Result<Self, Failure> {
        if let Some(why) = super::unable() {
            return Err(why.into());
        }
        #[cfg(not(target_os = "macos"))]
        let card = !processor && super::vulkan::available();
        #[cfg(target_os = "macos")]
        let card = !processor;
        if card {
            transcribe_cpp::init_backends_default()?;
        } else {
            // Never as much as looks for a graphics card.
            transcribe_cpp::init_backends_with(None::<&Path>, BackendMask::for_backend(Backend::Cpu))?;
        }
        let on = |backend| Model::load_with(file, &ModelOptions { backend, ..ModelOptions::default() });
        let model = if card { on(Backend::Auto).or_else(|_| on(Backend::Cpu)) } else { on(Backend::Cpu) }?;
        let used = model.device()?;
        let graphics = matches!(used.device_type, DeviceType::Gpu | DeviceType::Igpu);
        let can = model.capabilities()?;
        let family = model.arch();
        // The graphics card does the work: more threads would only wait for it, and keep the processor busy.
        let threads = i32::from(graphics);
        let mut session = model.session_with(&SessionOptions { n_threads: threads, ..SessionOptions::default() })?;
        session.set_cancel_token(cancel);
        let detector = detector.and_then(|file| {
            let model =
                Model::load_with(file, &ModelOptions { backend: Backend::Cpu, ..ModelOptions::default() }).ok()?;
            let frame = usize::try_from(model.vad_info().ok()?.frame_samples).ok().filter(|frame| *frame > 0)?;
            Some((model.vad_session().ok()?, frame))
        });
        let asked = usize::try_from(can.max_audio_ms).unwrap_or_default() * RATE / 1000;
        let most = match family.as_str() {
            // Both are made for clips of about this length, whatever they take.
            "whisper" => RATE * 30,
            family if family.starts_with("cohere") => RATE * 35,
            _ => RATE * 60,
        };
        let words = if family == "whisper" && model.supports(Feature::ContextPrompt) {
            Words::Prompt
        } else if model.supports(Feature::Vocabulary) {
            match family.as_str() {
                "parakeet" => Words::Leant(128),
                family if family.starts_with("qwen") => Words::Listed(48),
                _ => Words::Listed(128),
            }
        } else {
            Words::Ignored
        };
        let mut engine = Self {
            session,
            detector,
            live: streaming(&model).map_or(Live::Again, Live::Stream),
            pace: Duration::MAX,
            spoke: None,
            cancel: cancel.clone(),
            guessing: Arc::default(),
            most: if asked == 0 { most } else { most.min(asked) },
            words,
            languages: can.languages,
            device: if used.description.is_empty() { used.name } else { used.description },
            graphics,
            last: Instant::now(),
        };
        engine.warm_up();
        Ok(engine)
    }

    /// Has the model hear silence, so that the first words do not wait for shaders to be made and memory
    /// to be set aside, and finds out how it keeps up with somebody talking on this computer.
    fn warm_up(&mut self) {
        let silence = vec![0.0; RATE * 8];
        let options = RunOptions::default();
        for length in [SHORTEST, silence.len(), PART + RATE * 4] {
            // Each length is a little work of its own for a graphics driver, the first time.
            let _ = self.graphics.then(|| self.session.run(&vec![0.0; length], &options));
        }
        let started = Instant::now();
        let heard = self.session.run(&silence, &options);
        self.pace = if heard.is_ok() { started.elapsed() } else { Duration::MAX };
        self.live = match std::mem::replace(&mut self.live, Live::No) {
            _ if self.pace < QUICK => Live::Again,
            Live::Stream(how) if self.keeps_up(&how, &silence) => Live::Stream(how),
            _ if self.pace < STEADY => Live::Again,
            _ => Live::No,
        };
        self.last = Instant::now();
    }

    /// Whether a stream takes less than half as long as the talking.
    fn keeps_up(&mut self, how: &StreamOptions, silence: &[f32]) -> bool {
        let started = Instant::now();
        let Ok(mut stream) = self.session.stream(&RunOptions::default(), how) else { return false };
        let mut fed = 0;
        let kept_up = silence.chunks(FEED * 4).all(|chunk| {
            fed += chunk.len();
            // The first half second may take a little longer.
            stream.feed(chunk).is_ok() && started.elapsed().as_secs_f32() < 0.5 + (fed / 2) as f32 / RATE as f32
        });
        kept_up && stream.finalize().is_ok()
    }

    /// Listens to one utterance, from its beginning to its end. `None` when it was cancelled.
    fn listen(
        &mut self,
        begin: &Begin,
        messages: &Receiver<Message>,
        output: &mut impl Write,
    ) -> Result<Option<String>, Failure> {
        let options = self.options(begin);
        self.spoke = None;
        if self.graphics && self.last.elapsed() > ASLEEP {
            let _ = self.session.run(&vec![0.0; SHORTEST], &RunOptions::default());
        }
        let mut detector = self.detector.take();
        if let Some((detector, _)) = &mut detector {
            detector.stream_reset();
        }
        let mut recording = Recording { detector, ..Recording::default() };
        let mut say = |sure: &str, guess: &str| {
            let said = json!({ "id": begin.id, "sure": sure, "guess": guess });
            wire::write(output, wire::PARTIAL, said.to_string().as_bytes())
        };
        let heard = match std::mem::replace(&mut self.live, Live::No) {
            Live::Stream(how) if begin.live => {
                let heard = self.along(&how, &options, &mut recording, messages, &mut say);
                self.live = Live::Stream(how);
                heard
            }
            live => {
                let show = begin.live && matches!(live, Live::Again);
                self.live = live;
                self.again(show, &options, &mut recording, messages, &mut say)
            }
        };
        self.detector = recording.detector.take();
        self.last = Instant::now();
        heard
    }

    /// Writes along with a model made for it, and hears it all once more at the end: a stream hears each
    /// word with little of what follows it.
    fn along(
        &mut self,
        how: &StreamOptions,
        options: &RunOptions,
        recording: &mut Recording,
        messages: &Receiver<Message>,
        say: &mut impl FnMut(&str, &str) -> io::Result<()>,
    ) -> Result<Option<String>, Failure> {
        let mut stream = self.session.stream(&RunOptions { vocabulary: Vec::new(), ..options.clone() }, how)?;
        let (mut fed, mut ended) = (0, false);
        while !ended {
            let Some(over) = recording.more(messages) else { return Ok(None) };
            ended = over;
            if ended {
                recording.clip.resize(recording.clip.len() + AFTER, 0.0);
            }
            let new = &recording.clip[fed..];
            if new.len() < FEED && !ended {
                continue;
            }
            fed += new.len();
            if stream.feed(new)?.result_changed && recording.heard() {
                let text = stream.text();
                say(&text.committed, &text.tentative)?;
            }
        }
        stream.finalize()?;
        let written = stream.text().full.trim().to_owned();
        drop(stream);
        recording.clip.truncate(recording.clip.len() - AFTER);
        if !recording.spoken() {
            return Ok(Some(String::new()));
        }
        let finished = written.ends_with(['.', '?', '!', '…', '。', '？', '！']);
        let takes = self.pace.mul_f32(recording.clip.len() as f32 / (RATE * 8) as f32);
        if finished && takes > ONCE_MORE {
            return Ok(Some(written));
        }
        let text = self.parts(&recording.clip, options)?;
        // Heard whole it came to nothing: what was written stands.
        Ok(Some(if text.is_empty() { written } else { text }))
    }

    /// Hears what is said part by part, and what is being said (with `show`) again and again.
    fn again(
        &mut self,
        show: bool,
        options: &RunOptions,
        recording: &mut Recording,
        messages: &Receiver<Message>,
        say: &mut impl FnMut(&str, &str) -> io::Result<()>,
    ) -> Result<Option<String>, Failure> {
        let part = self.most.min(PART);
        // What was said up to `from`; the sound that was last heard of what follows, and as what.
        let (mut sure, mut from) = (String::new(), 0);
        let (mut heard_to, mut guess, mut pause) = (0, String::new(), AGAIN);
        loop {
            let Some(ended) = recording.more(messages) else { return Ok(None) };
            if ended {
                break;
            }
            while recording.clip.len() - from > part + RATE * 2 {
                let end = from + clip::cut(&recording.clip[from..], part);
                clip::join(&mut sure, &transcribe(&mut self.session, &recording.clip[from..end], options)?);
                from = end;
                guess.clear();
            }
            if show && recording.heard() && recording.clip.len().saturating_sub(heard_to) >= pause {
                heard_to = recording.clip.len();
                let started = Instant::now();
                self.guessing.store(true, Ordering::SeqCst);
                let now = transcribe(&mut self.session, &recording.clip[from..], options);
                self.guessing.store(false, Ordering::SeqCst);
                // At most a third of the time goes into it, so that a slower computer stays usable.
                pause = AGAIN.max((started.elapsed().as_secs_f32() * 3.0 * RATE as f32) as usize);
                // Stopped, as they are done. Anything else that is wrong shows when all of it is heard.
                let Ok(now) = now else { continue };
                // Heard the same twice, it is likely to stay.
                let same = clip::agreed(&guess, &now);
                let mut stays = sure.clone();
                clip::join(&mut stays, &now[..same]);
                if !stays.is_empty() || !now.is_empty() {
                    say(&stays, &now[same..])?;
                }
                guess = now;
            }
        }
        // Their end may have come to stop a guess that was over already.
        self.cancel.reset();
        if !recording.spoken() {
            return Ok(Some(sure));
        }
        let started = Instant::now();
        clip::join(&mut sure, &self.parts(&recording.clip[from..], options)?);
        self.spoke = Some((started.elapsed(), recording.clip.len() - from));
        Ok(Some(sure))
    }

    /// Milliseconds eight seconds of speech take, going by the words that were last said; none when those
    /// were too few to tell, since a second of speech is mostly the work of getting started.
    fn spoken_pace(&self) -> Option<u32> {
        let (took, samples) = self.spoke.filter(|(_, samples)| *samples >= TELLING)?;
        let ms = took.as_millis() * (RATE as u128 * 8) / samples as u128;
        Some(u32::try_from(ms).unwrap_or(u32::MAX).max(1))
    }

    /// What is said in `clip`, however long it is.
    fn parts(&mut self, clip: &[f32], options: &RunOptions) -> Result<String, Failure> {
        let mut text = String::new();
        for part in clip::parts(clip, self.most) {
            clip::join(&mut text, &transcribe(&mut self.session, &clip[part], options)?);
        }
        Ok(text)
    }

    /// How the model is run for `begin`.
    fn options(&self, begin: &Begin) -> RunOptions {
        let mut options = RunOptions { language: known_as(&begin.language, &self.languages), ..RunOptions::default() };
        match self.words {
            Words::Listed(most) => options.vocabulary = begin.words.iter().take(most).cloned().collect(),
            Words::Leant(most) => options.vocabulary = leant(&begin.words, most),
            Words::Prompt if !begin.words.is_empty() => {
                // What came before, as far as the model knows: it goes on in the same spelling.
                let mut prompt = String::new();
                for word in &begin.words {
                    if prompt.len() + word.len() > 500 {
                        break;
                    }
                    prompt.push_str(if prompt.is_empty() { "" } else { ", " });
                    prompt.push_str(word);
                }
                options.prompt = Some(prompt + ".");
            }
            Words::Prompt | Words::Ignored => {}
        }
        options
    }
}

/// `words` as a model is told them that finishes a word of its list once it has begun it: at most `most`,
/// the first ones first.
///
/// Such a model is held to what it began, and the further into a word it is, the more any other word
/// costs it. With "Open a new tab" in its list it writes that for "open a new thread", and with
/// `antigravity.json` it ends the sentence after "Antigravity" and writes nothing of what follows (both
/// measured with Parakeet Unified). It is not held to what it has finished. So every word comes with its
/// leading parts ("Open", "Open a", "Open a new"; `antigravity`): from the end of each the model only
/// leans towards the next, and what was said instead wins. A word that does not fit with its parts is left
/// out with all that follow it, never told without them.
fn leant(words: &[String], most: usize) -> Vec<String> {
    let mut list: Vec<String> = Vec::new();
    for word in words {
        let word = word.trim();
        // A part ends where something follows a letter or digit that is neither.
        let ends =
            word.char_indices().filter(|(at, c)| !c.is_alphanumeric() && word[..*at].ends_with(char::is_alphanumeric));
        let parts = ends.map(|(at, _)| &word[..at]).chain((!word.is_empty()).then_some(word));
        let new: Vec<&str> = parts.filter(|part| !list.iter().any(|told| told == part)).collect();
        if list.len() + new.len() > most {
            break;
        }
        list.extend(new.into_iter().map(str::to_owned));
    }
    list
}

/// What a model that can be told of `languages` calls `language`. `None` when it cannot be told of it, and
/// finds out: naming one it does not know is an error to it.
fn known_as(language: &str, languages: &[String]) -> Option<String> {
    let other = match language {
        "" => return None,
        "no" => "nb",
        "fil" => "tl",
        "he" => "iw",
        "jv" => "jw",
        same => same,
    };
    let find = |wanted: &str| {
        let region = |known: &&String| known.split(['-', '_']).next() == Some(wanted);
        languages.iter().find(|known| *known == wanted).or_else(|| languages.iter().find(region)).cloned()
    };
    find(language).or_else(|| find(other))
}

/// What is said in `clip`.
fn transcribe(session: &mut Session, clip: &[f32], options: &RunOptions) -> Result<String, Failure> {
    let mut padded = clip.to_vec();
    padded.resize((clip.len() + AFTER).max(SHORTEST), 0.0);
    let text = session.run(&padded, options)?.text;
    // What Whisper learned from subtitles and writes where nothing is said.
    let invented = text.contains("Amara.org") || text.contains("amara.org");
    Ok(if invented { String::new() } else { text.trim().to_owned() })
}

/// How `model` writes along, if it was made to: with half a second between a word and its text, the least
/// that costs no accuracy worth mentioning. (A model that only hears a window again and again when it
/// streams is better off with [`Live::Again`], which does the same with all that was said.)
fn streaming(model: &Model) -> Option<StreamOptions> {
    let kept = model.accepts_ext(ExtSlot::Stream, sys::TRANSCRIBE_EXT_KIND_PARAKEET_STREAM);
    let family = StreamExtension::ParakeetStream(ParakeetStreamOptions { att_context_right: Some(6) });
    kept.then(|| StreamOptions { family: Some(family), ..StreamOptions::default() })
}

/// What was recorded of one utterance so far.
#[derive(Default)]
struct Recording {
    detector: Option<(VadSession, usize)>,
    /// What the model hears: without the long pauses, where there is a detector.
    clip: Vec<f32>,
    /// What came in after the last whole frame of the detector.
    loose: Vec<f32>,
    pauses: Pauses,
}

impl Recording {
    /// Waits for more sound and takes in all there is: whether the utterance ended with it, or `None` when
    /// it was cancelled.
    fn more(&mut self, messages: &Receiver<Message>) -> Option<bool> {
        let mut message = messages.recv().ok()?;
        loop {
            match message {
                Message::Audio(samples) => self.add(&samples),
                Message::End => {
                    self.finish();
                    return Some(true);
                }
                // Put off to the one who waits for the next utterance: there is nothing more to this one.
                Message::Cancel | Message::Begin(_) | Message::Load { .. } => return None,
            }
            message = match messages.try_recv() {
                Ok(message) => message,
                Err(TryRecvError::Empty) => return Some(false),
                Err(TryRecvError::Disconnected) => return None,
            };
        }
    }

    fn add(&mut self, samples: &[f32]) {
        let Some((detector, frame)) = &mut self.detector else {
            self.clip.extend_from_slice(samples);
            return;
        };
        self.loose.extend_from_slice(samples);
        let whole = self.loose.len() - self.loose.len() % *frame;
        for frame in self.loose[..whole].chunks_exact(*frame) {
            // One it cannot judge is speech: nothing said is lost to it.
            let speech = detector.stream_feed(frame).ok().and_then(|judged| judged.probs.last().copied());
            self.pauses.add(frame, speech.unwrap_or(1.0), &mut self.clip);
        }
        self.loose.drain(..whole);
    }

    fn finish(&mut self) {
        self.clip.append(&mut self.loose);
    }

    /// Whether speech was heard so far. Without a detector it is taken for granted.
    fn heard(&self) -> bool {
        self.detector.is_none() || self.pauses.heard
    }

    /// Whether anything was said, now that it is over.
    fn spoken(&self) -> bool {
        self.heard() && !clip::silent(&self.clip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_is_told_the_language_by_the_name_it_knows() {
        let known = ["en-US", "en-GB", "nl", "tl", "nb-NO"].map(str::to_owned);
        assert_eq!(known_as("nl", &known).as_deref(), Some("nl"));
        assert_eq!(known_as("en", &known).as_deref(), Some("en-US"));
        assert_eq!(known_as("no", &known).as_deref(), Some("nb-NO"));
        assert_eq!(known_as("fil", &known).as_deref(), Some("tl"));
        assert_eq!(known_as("de", &known), None, "it finds out by itself");
        assert_eq!(known_as("", &known), None);
    }

    #[test]
    fn a_model_that_finishes_what_it_began_is_told_every_part_of_a_word() {
        let told = |words: &[&str], most| leant(&words.iter().map(|word| (*word).to_owned()).collect::<Vec<_>>(), most);
        assert_eq!(told(&["AtroxaBot", " wgpu ", ""], 8), ["AtroxaBot", "wgpu"]);
        assert_eq!(told(&["Open a new tab"], 8), ["Open", "Open a", "Open a new", "Open a new tab"]);
        assert_eq!(told(&["antigravity.json", "Antigravity"], 8), ["antigravity", "antigravity.json", "Antigravity"]);
        assert_eq!(told(&["speech-pace.json"], 8), ["speech", "speech-pace", "speech-pace.json"]);
        assert_eq!(
            told(&["Jerry's", "C++", ".NET", "日本 語"], 9),
            ["Jerry", "Jerry's", "C", "C++", ".NET", "日本", "日本 語"]
        );
        // A part that is a word of the list already is told once.
        assert_eq!(told(&["Claude", "Claude Code"], 8), ["Claude", "Claude Code"]);
        // Never a word without its parts: that one is held to, and what follows it is lost.
        assert_eq!(told(&["wgpu", "Open a new tab", "winit"], 3), ["wgpu"]);
        assert_eq!(told(&["a", "b", "c"], 2), ["a", "b"]);
    }
}
