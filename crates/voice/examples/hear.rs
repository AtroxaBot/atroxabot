//! Writes down WAV files with a speech model, as the app does, and says how long everything took:
//!
//! `cargo run --release -p atroxabot-voice --example hear -- <model.gguf> [--detector <silero.gguf>]
//! [--language nl] [--words "AtroxaBot,Codex"] [--processor] [--talk] [--partials] [--with <atroxabot>]
//! <file.wav>...`
//!
//! With `--talk` the sound is sent as fast as somebody speaks, so the words that show meanwhile come as
//! they would in the app; without it, at once. With `--with` the built app is the process that hears, as it
//! is for its user, rather than this program.

use std::process::ExitCode;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use atroxabot_voice::hear::{self, Ears, Heard, Listen, Model};

/// The samples of a 16-bit mono WAV file of 16 kHz.
fn samples(file: &str) -> Vec<i16> {
    let bytes = std::fs::read(file).unwrap_or_else(|e| panic!("{file}: {e}"));
    let data = bytes.windows(4).position(|name| name == b"data").expect("a WAV file");
    bytes[data + 8..].as_chunks::<2>().0.iter().map(|sample| i16::from_le_bytes(*sample)).collect()
}

fn main() -> ExitCode {
    let mut arguments = std::env::args().skip(1);
    let (mut files, mut model, mut how) = (Vec::new(), Model::default(), Listen::default());
    let (mut talk, mut partials, mut with) = (false, false, None);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            hear::ARGUMENT => return hear::serve(),
            "--detector" => model.detector = arguments.next().map(Into::into),
            "--language" => how.language = arguments.next().unwrap_or_default(),
            "--words" => {
                how.words =
                    arguments.next().unwrap_or_default().split(',').map(|word| word.trim().to_owned()).collect();
            }
            "--processor" => model.processor = true,
            "--talk" => talk = true,
            "--partials" => partials = true,
            "--with" => with = arguments.next().map(std::path::PathBuf::from),
            file => files.push(file.to_owned()),
        }
    }
    if files.len() < 2 {
        eprintln!("usage: hear <model.gguf> <file.wav>...");
        return ExitCode::FAILURE;
    }
    model.file = files.remove(0).into();
    how.live = talk;
    let (sender, heard) = mpsc::channel();
    let program = with.unwrap_or_else(|| std::env::current_exe().expect("this program"));
    let mut ears = Ears::new(program, move |what| drop(sender.send(what))).expect("a thread");
    let started = Instant::now();
    ears.hear_with(Some(model));
    ears.wake();
    for file in files {
        let clip = samples(&file);
        let seconds = clip.len() as f32 / hear::RATE as f32;
        let mut begun = Instant::now();
        let mut first = None;
        let mut sent = !talk;
        ears.begin(how.clone());
        if talk {
            for chunk in clip.chunks(hear::RATE as usize / 50) {
                ears.audio(chunk.to_vec());
                std::thread::sleep(Duration::from_millis(20).saturating_sub(Duration::from_micros(600)));
                while let Ok(what) = heard.try_recv() {
                    if let Heard::Partial { sure, guess, .. } = &what {
                        first.get_or_insert_with(|| begun.elapsed());
                        if partials {
                            println!("  {:5.2}s {sure} | {guess}", begun.elapsed().as_secs_f32());
                        }
                    } else {
                        println!("  {what:?} after {:.2}s", started.elapsed().as_secs_f32());
                    }
                }
            }
            begun = Instant::now();
            sent = true;
        } else {
            ears.audio(clip);
        }
        ears.end();
        assert!(sent);
        loop {
            match heard.recv_timeout(Duration::from_secs(200)).expect("an answer") {
                Heard::Done { text, pace, .. } => {
                    let took = begun.elapsed().as_millis();
                    println!("{file} ({seconds:.1}s): {took} ms, pace {pace} ms, first words {first:?}\n  {text}");
                    break;
                }
                Heard::Failed { why, .. } => {
                    println!("{file}: FAILED: {why}");
                    break;
                }
                Heard::Partial { .. } => {}
                what => {
                    println!("{what:?} after {:.2}s", started.elapsed().as_secs_f32());
                    begun = Instant::now();
                }
            }
        }
    }
    ExitCode::SUCCESS
}
