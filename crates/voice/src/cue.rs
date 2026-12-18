//! The short sounds that say when somebody is listened to: they look at what they write, not at the app.
//!
//! They are clicks, not notes: a note rings and asks to be heard, a click is over before it is noticed and
//! still felt. Each is made of taps, and a tap of two things that every struck object has: the touch, a
//! few high partials that are gone in a few thousandths of a second, and the body, a low note that drops as
//! it dies away, like a knuckle on wood. Listening starts with two taps, the second higher, as a switch
//! that is pressed and lets go; it ends with one, lower and softer; what is forgotten falls dull. To hear
//! them: `cargo test -p atroxabot-voice cues_through_the_speakers -- --ignored` plays them as the app does,
//! and with `ATROXABOT_CUES=<folder>`, `cues_to_listen_to` writes them as files.

use std::f32::consts::TAU;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crate::audio::{self, Io, lock};

/// A short sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cue {
    /// Listening starts: a click of two taps, the second higher.
    Start,
    /// It is over: one tap, lower and softer.
    Stop,
    /// What was said is forgotten: one dull tap that falls away.
    Cancel,
}

/// How loud it is at most, on the `i16` scale: a knock on wood, not an alarm. A click is so short that it
/// sounds far softer than a note of the same height.
const LOUDNESS: f32 = 6_800.0;
/// How long a tap is heard, in seconds: what is left of it by then is faded out.
const LASTS: f32 = 0.11;
/// How fast a body falls from the note it was struck at to the one it dies on, in seconds.
const FALLS: f32 = 0.012;
/// The partials of a touch, in hertz, and how much there is of each. They are not each other's multiples,
/// so it is a tick and no tone.
const TOUCH: [(f32, f32); 3] = [(2_100.0, 0.5), (3_700.0, 0.3), (5_300.0, 0.2)];

/// One tap of a cue.
#[derive(Clone, Copy)]
struct Tap {
    /// When it falls, in seconds after the cue began.
    at: f32,
    /// The note its body is struck at and the one it dies on, in hertz.
    body: (f32, f32),
    /// How fast the body dies away: so many times e a second.
    dies: f32,
    /// How much there is of the touch beside the body.
    touch: f32,
    /// How loud it is beside the cue's other taps.
    loud: f32,
}

impl Tap {
    /// The tap `since` seconds after it fell.
    fn sounds(self, since: f32) -> f32 {
        if !(0.0..LASTS).contains(&since) {
            return 0.0;
        }
        let (high, low) = self.body;
        // How many turns a note has made that began at `high` and falls to `low`.
        let turns = low * since + (high - low) * FALLS * (1.0 - (-since / FALLS).exp());
        // A little of a partial that is no octave makes it wood rather than a whistle; it is gone sooner.
        let wood = 0.3 * (TAU * turns * 2.4).sin() * (-since * self.dies * 1.5).exp();
        // The body comes up in a thousandth of a second: the touch is what is sharp.
        let body = ((TAU * turns).sin() + wood) * (-since * self.dies).exp() * (since / 0.001).min(1.0);
        let touch: f32 = TOUCH.iter().map(|(hertz, part)| part * (TAU * hertz * since).sin()).sum();
        let touch = touch * (-since * 420.0).exp();
        let ends = (1.0 - since / LASTS).powi(2);
        self.loud * (body + self.touch * touch) * ends
    }
}

impl Cue {
    /// Its taps.
    const fn taps(self) -> &'static [Tap] {
        match self {
            Self::Start => &[
                Tap { at: 0.0, body: (470.0, 340.0), dies: 52.0, touch: 0.7, loud: 0.75 },
                Tap { at: 0.062, body: (700.0, 520.0), dies: 46.0, touch: 0.8, loud: 1.0 },
            ],
            Self::Stop => &[Tap { at: 0.0, body: (520.0, 330.0), dies: 44.0, touch: 0.5, loud: 0.85 }],
            Self::Cancel => &[Tap { at: 0.0, body: (340.0, 210.0), dies: 30.0, touch: 0.15, loud: 0.8 }],
        }
    }

    /// How loud its loudest moment is, of [`LOUDNESS`].
    fn level(self) -> f32 {
        self.taps().iter().map(|tap| tap.loud).fold(0.0, f32::max)
    }

    /// The sound at `rate` samples a second.
    fn samples(self, rate: u32) -> Vec<i16> {
        let rate = rate as f32;
        let seconds = self.taps().iter().map(|tap| tap.at).fold(0.0, f32::max) + LASTS;
        let sound: Vec<f32> = (0..(seconds * rate) as usize)
            .map(|at| self.taps().iter().map(|tap| tap.sounds(at as f32 / rate - tap.at)).sum())
            .collect();
        // As loud as it is meant to be, whatever its parts add up to.
        let loudest = sound.iter().fold(0.0_f32, |most, sample| most.max(sample.abs())).max(f32::EPSILON);
        let scale = LOUDNESS * self.level() / loudest;
        sound.iter().map(|sample| (sample * scale) as i16).collect()
    }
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

    const ALL: [Cue; 3] = [Cue::Start, Cue::Stop, Cue::Cancel];

    #[test]
    fn a_cue_starts_and_ends_in_silence_and_is_never_loud() {
        for cue in ALL {
            for rate in [16_000, 44_100, 48_000] {
                let samples = cue.samples(rate);
                let (first, last) = (samples[0], samples[samples.len() - 1]);
                assert!(first.abs() < 60 && last.abs() < 60, "{cue:?} clicks: {first} {last}");
                let loudest = samples.iter().map(|sample| sample.unsigned_abs()).max().unwrap();
                assert!((3_000..7_000).contains(&loudest), "{cue:?}: {loudest}");
                assert!(samples.len() < rate as usize / 3);
            }
        }
    }

    /// How much of `samples` is there in the `part` of it (`0..=1` of its length), by its power.
    fn power(samples: &[i16], part: std::ops::Range<f32>) -> f64 {
        let at = |share: f32| (samples.len() as f32 * share) as usize;
        samples[at(part.start)..at(part.end)].iter().map(|sample| f64::from(*sample).powi(2)).sum()
    }

    #[test]
    fn a_cue_is_a_click_and_no_note() {
        for cue in ALL {
            let samples = cue.samples(48_000);
            // A note rings on; of a click nearly nothing is left in its last third.
            let (whole, tail) = (power(&samples, 0.0..1.0), power(&samples, 0.67..1.0));
            assert!(tail < whole * 0.01, "{cue:?} rings: {:.4}", tail / whole);
            // And it is there at once: the loudest moment of its first tap comes within 8 ms.
            let first = &samples[..48_000 / 20];
            let loudest = first.iter().map(|sample| sample.unsigned_abs()).max().unwrap();
            let peak = first.iter().position(|sample| sample.unsigned_abs() == loudest).unwrap();
            assert!(peak < 48_000 * 8 / 1000, "{cue:?} swells: {peak}");
        }
        // Starting is two taps, ending one: they are told apart without listening for a pitch.
        let start = Cue::Start.samples(48_000);
        assert!(power(&start, 0.0..0.3) > 0.0 && power(&start, 0.36..0.7) > power(&start, 0.2..0.36) * 4.0);
        assert_eq!((Cue::Stop.taps().len(), Cue::Cancel.taps().len()), (1, 1));
    }

    #[test]
    #[ignore = "plays the sounds through this computer's speakers, the way the app does"]
    fn cues_through_the_speakers() {
        let io = Arc::new(Io::new());
        assert!(audio::open_speakers(&io, None).is_ok(), "there are speakers to play them through");
        for cue in ALL {
            play(cue, "");
            thread::sleep(Duration::from_millis(1_200));
        }
    }

    #[test]
    #[ignore = "writes the sounds as WAV files to listen to: set ATROXABOT_CUES to a folder"]
    fn cues_to_listen_to() {
        let Some(folder) = std::env::var_os("ATROXABOT_CUES").map(std::path::PathBuf::from) else { return };
        std::fs::create_dir_all(&folder).expect("a folder");
        let rate = 48_000_u32;
        for cue in ALL {
            let samples = cue.samples(rate);
            let bytes = u32::try_from(samples.len() * 2).expect("short");
            let mut wav = Vec::new();
            wav.extend_from_slice(b"RIFF");
            wav.extend_from_slice(&(36 + bytes).to_le_bytes());
            wav.extend_from_slice(b"WAVEfmt ");
            // 16 bytes of format: PCM, one channel, the rate, bytes a second, bytes a frame, bits a sample.
            wav.extend_from_slice(&16_u32.to_le_bytes());
            wav.extend_from_slice(&1_u16.to_le_bytes());
            wav.extend_from_slice(&1_u16.to_le_bytes());
            wav.extend_from_slice(&rate.to_le_bytes());
            wav.extend_from_slice(&(rate * 2).to_le_bytes());
            wav.extend_from_slice(&2_u16.to_le_bytes());
            wav.extend_from_slice(&16_u16.to_le_bytes());
            wav.extend_from_slice(b"data");
            wav.extend_from_slice(&bytes.to_le_bytes());
            wav.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
            let name = format!("{cue:?}.wav").to_lowercase();
            std::fs::write(folder.join(name), wav).expect("written");
        }
    }
}
