//! The short sounds that say when somebody is listened to: they look at what they write, not at the app.

use std::f32::consts::TAU;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crate::audio::{self, Io, lock};

/// A short sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cue {
    /// Listening starts: two notes going up.
    Start,
    /// It is over: the same two going down.
    Stop,
    /// What was said is forgotten: one low note.
    Cancel,
}

/// How loud it is at most, on the `i16` scale: a knock on wood, not an alarm.
const LOUDNESS: f32 = 3_600.0;
/// How long after a note the next one begins, in seconds.
const STEP: f32 = 0.075;
/// How long a note rings, in seconds.
const RINGS: f32 = 0.16;

impl Cue {
    /// The notes, in hertz.
    const fn notes(self) -> &'static [f32] {
        match self {
            Self::Start => &[587.33, 880.0],
            Self::Stop => &[880.0, 587.33],
            Self::Cancel => &[392.0],
        }
    }

    /// The sound at `rate` samples a second.
    fn samples(self, rate: u32) -> Vec<i16> {
        let rate = rate as f32;
        let seconds = STEP * (self.notes().len() - 1) as f32 + RINGS;
        (0..(seconds * rate) as usize)
            .map(|at| {
                let now = at as f32 / rate;
                let sum: f32 = self
                    .notes()
                    .iter()
                    .zip(0u8..)
                    .map(|(note, index)| ring(*note, now - STEP * f32::from(index)))
                    .sum();
                (sum * LOUDNESS) as i16
            })
            .collect()
    }
}

/// A struck note, `since` seconds after it was struck: a soft start, a little of its octave, and then less
/// and less of it.
fn ring(note: f32, since: f32) -> f32 {
    if !(0.0..RINGS).contains(&since) {
        return 0.0;
    }
    let struck = (since / 0.006).min(1.0);
    let fading = (-since * 26.0).exp() * (1.0 - since / RINGS);
    struck * fading * ((TAU * note * since).sin() + 0.22 * (TAU * note * 2.0 * since).sin())
}

/// Plays `cue` through the speakers called `device` (the system's for an empty name), on a thread of its own.
/// Where there are none, nothing is heard: it only underlines what shows.
pub fn play(cue: Cue, device: &str) {
    let device = Some(device.to_owned()).filter(|name| !name.is_empty());
    let _ = thread::Builder::new().name("atroxabot-cue".into()).spawn(move || {
        let io = Arc::new(Io::new());
        let open = |name: Option<&str>| audio::open_speakers(&io, name);
        let Ok(speakers) = open(device.as_deref()).or_else(|_| open(None)) else { return };
        let samples = cue.samples(speakers.rate);
        let lasts = Duration::from_secs_f64(samples.len() as f64 / f64::from(speakers.rate.max(1)));
        lock(&io.playback).queue.extend(samples);
        // What the device still holds when the last sample was taken plays out too.
        thread::sleep(lasts + Duration::from_millis(250));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cue_starts_and_ends_in_silence_and_is_never_loud() {
        for cue in [Cue::Start, Cue::Stop, Cue::Cancel] {
            for rate in [16_000, 44_100, 48_000] {
                let samples = cue.samples(rate);
                let (first, last) = (samples[0], samples[samples.len() - 1]);
                assert!(first.abs() < 60 && last.abs() < 60, "{cue:?} clicks: {first} {last}");
                let loudest = samples.iter().map(|sample| sample.unsigned_abs()).max().unwrap();
                assert!((1_000..6_500).contains(&loudest), "{cue:?}: {loudest}");
                assert!(samples.len() < rate as usize / 3);
            }
        }
    }
}
