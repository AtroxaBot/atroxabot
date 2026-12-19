//! How quick this computer is with the speech models that listened on it.
//!
//! The catalog knows how long a laptop without a graphics card takes ([`SpeechModel::work`]); what the user
//! waits for is their own computer. The engine finds that out as it goes: when it loads a model it has it
//! hear eight seconds of silence, to know whether it can write along, and after every dictation of some
//! length it says how long the words took. Silence is quicker to hear than speech (on a graphics card about
//! twice), so a figure from speech stands, and one from silence only until there is one. That one figure
//! is kept here, per model, and from it comes what a model's card says of the wait: measured for a model
//! that listened here, worked out for the others from how much quicker or slower this computer was than
//! the laptop. Nothing is measured for the list: a model that never listened here has no figure of its
//! own, and before any did, none has.
//!
//! Kept with it is which program last had the model ready ([`Paces::ready`]). A graphics driver does its
//! work for a model once for every program that asks, by where that program is: measured on an RTX 4060,
//! a copy of the app the driver had not seen needed 18 to 22 seconds before it listened, and 1.3
//! from then on, also with a newer version put in its place. So a program that never had the model ready
//! loads it once as it starts ([`Paces::was_ready`]), rather than under the user's first words.

use std::collections::BTreeMap;
use std::fs;

use serde::{Deserialize, Serialize};

use super::SpeechModel;
use crate::config::write_private;
use crate::{Config, Result};

/// The file it is kept in.
const FILE: &str = "speech-pace.json";
/// The engine has a model hear this many milliseconds.
const HEARD: u64 = 8_000;
/// What a wait is said of: a sentence of this many milliseconds, as the catalog's figures are.
const SENTENCE: u64 = 11_000;

/// How quick this computer was with one model.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pace {
    /// Milliseconds it took to hear eight seconds.
    pub took: u32,
    /// What it ran on, by name.
    pub device: String,
    /// It was told to hear with the processor, also where a graphics card could.
    pub processor: bool,
    /// That was speech, rather than the silence a model hears when it is loaded.
    pub spoken: bool,
    /// The program that last had the model ready, as it names itself; none when none had.
    pub by: String,
}

/// How long somebody waits for their words once they stop speaking a sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wait<'a> {
    /// In milliseconds.
    pub ms: u32,
    /// What the model ran on when that was measured; none when it was worked out from other models.
    pub on: Option<&'a str>,
}

/// What was measured on this computer, by the model's id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Paces(BTreeMap<String, Pace>);

impl Paces {
    /// What is kept. Nothing when nothing is, or it cannot be read.
    #[must_use]
    pub fn load() -> Self {
        let read = || serde_json::from_slice(&fs::read(Config::dir().ok()?.join(FILE)).ok()?).ok();
        read().unwrap_or_default()
    }

    /// Keeps it.
    ///
    /// # Errors
    /// No home directory, or any I/O failure.
    pub fn save(&self) -> Result<()> {
        write_private(&Config::dir()?.join(FILE), &serde_json::to_vec(self)?)
    }

    /// Whether nothing was measured here yet.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The model `id` was measured. Returns whether that says something new, which is then worth keeping.
    /// On the same device a figure from silence never takes the place of one from speech, and one of the
    /// same kind moves what is known a quarter of the way: one sentence is not the next.
    pub fn measured(&mut self, id: &str, mut pace: Pace) -> bool {
        if pace.took == 0 || SpeechModel::by_id(id).is_none() {
            return false;
        }
        // Who had it ready is another matter than how quick it was.
        pace.by = self.0.get(id).map(|known| known.by.clone()).unwrap_or_default();
        let known = self.0.get(id).filter(|known| known.processor == pace.processor && known.device == pace.device);
        if let Some(known) = known {
            if known.spoken && !pace.spoken {
                return false;
            }
            if known.spoken == pace.spoken {
                let (old, new) = (u64::from(known.took), u64::from(pace.took));
                pace.took = clamped((old * 3 + new) / 4);
                // A twentieth more or less is the same computer on another day.
                if u64::from(pace.took).abs_diff(old) * 20 <= old {
                    return false;
                }
            }
        }
        self.0.insert(id.to_owned(), pace);
        true
    }

    /// Whether `program` had the model `id` ready before: the graphics driver's work for it is done.
    #[must_use]
    pub fn was_ready(&self, id: &str, program: &str) -> bool {
        !program.is_empty() && self.0.get(id).is_some_and(|pace| pace.by == program)
    }

    /// `program` has the model `id` ready. Returns whether that is new, and so worth keeping.
    pub fn ready(&mut self, id: &str, program: &str) -> bool {
        if program.is_empty() || SpeechModel::by_id(id).is_none() || self.was_ready(id, program) {
            return false;
        }
        program.clone_into(&mut self.0.entry(id.to_owned()).or_default().by);
        true
    }

    /// How long this computer has somebody wait with `model`, hearing with the `processor` or not as the
    /// settings say: measured if it listened here that way, else worked out from the models that did, by how
    /// much quicker or slower than the catalog's laptop this computer was with them. None when none did.
    #[must_use]
    pub fn wait(&self, model: &SpeechModel, processor: bool) -> Option<Wait<'_>> {
        let here = |pace: &&Pace| pace.processor == processor && pace.took > 0;
        let sentence = |pace: &Pace| u64::from(pace.took) * SENTENCE / HEARD;
        if let Some(pace) = self.0.get(model.id).filter(here) {
            return Some(Wait { ms: clamped(sentence(pace)), on: Some(&pace.device) });
        }
        // Of a thousand milliseconds the laptop takes, this computer took so many.
        let quicker: Vec<u64> = (self.0.iter().filter(|(_, pace)| here(pace)))
            .filter_map(|(id, pace)| {
                let work = u64::from(SpeechModel::by_id(id)?.work);
                (work > 0).then(|| sentence(pace) * 1000 / work)
            })
            .collect();
        let known = u64::try_from(quicker.len()).ok().filter(|known| *known > 0 && model.work > 0)?;
        let ms = u64::from(model.work) * (quicker.iter().sum::<u64>() / known) / 1000;
        Some(Wait { ms: clamped(ms), on: None })
    }
}

/// `ms` as a figure that fits, and never nothing: a wait that was measured is one.
fn clamped(ms: u64) -> u32 {
    u32::try_from(ms).unwrap_or(u32::MAX).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pace(took: u32, processor: bool) -> Pace {
        let device = if processor { "Ryzen 7" } else { "RTX 4060" }.into();
        Pace { took, device, processor, ..Pace::default() }
    }

    fn spoken(took: u32) -> Pace {
        Pace { spoken: true, ..pace(took, false) }
    }

    fn model(id: &str) -> &'static SpeechModel {
        SpeechModel::by_id(id).expect("offered")
    }

    #[test]
    fn a_wait_is_measured_for_what_listened_here_and_worked_out_for_the_rest() {
        let mut paces = Paces::default();
        let (unified, whisper) = (model("parakeet-unified-en"), model("whisper-large-v3-turbo"));
        assert_eq!(paces.wait(unified, false), None, "nothing listened here yet");

        // Eight seconds in 104 ms: a sentence of eleven waits 143 ms.
        assert!(paces.measured(unified.id, pace(104, false)));
        assert_eq!(paces.wait(unified, false), Some(Wait { ms: 143, on: Some("RTX 4060") }));
        // The laptop takes 712 ms for it, this computer a fifth of that: so it will of the others'.
        let likely = paces.wait(whisper, false).expect("worked out");
        assert_eq!(likely.on, None);
        assert_eq!(likely.ms, whisper.work * 200 / 1000);

        // Told to hear with the processor, the graphics card's figure says nothing.
        assert_eq!(paces.wait(unified, true), None);
        assert_eq!(paces.wait(whisper, true), None);
    }

    #[test]
    fn only_what_is_new_is_worth_keeping() {
        let mut paces = Paces::default();
        let took = |paces: &Paces| paces.0["parakeet-unified-en"].took;
        assert!(paces.measured("parakeet-unified-en", pace(100, false)));
        assert!(!paces.measured("parakeet-unified-en", pace(115, false)), "the same computer on another day");
        assert!(paces.measured("parakeet-unified-en", pace(160, false)), "slower, and it stays so");
        assert_eq!(took(&paces), 115, "a quarter of the way there");

        // Speech takes the place of silence at once, and silence never that of speech.
        assert!(paces.measured("parakeet-unified-en", spoken(200)));
        assert_eq!(took(&paces), 200);
        assert!(!paces.measured("parakeet-unified-en", pace(60, false)));
        assert!(paces.measured("parakeet-unified-en", spoken(280)));
        assert_eq!(took(&paces), 220);

        // Another device is another matter, whatever was known.
        assert!(paces.measured("parakeet-unified-en", pace(700, true)), "the processor");
        assert_eq!(paces.wait(model("parakeet-unified-en"), true).map(|wait| wait.ms), Some(962));
        assert_eq!(paces.wait(model("parakeet-unified-en"), false), None);
        // Nothing was measured, or of a model nobody offers: nothing to keep.
        assert!(!paces.measured("parakeet-unified-en", pace(0, false)));
        assert!(!paces.measured("somebody-elses", pace(100, false)));
        assert!(!paces.is_empty());
    }

    #[test]
    fn the_program_that_had_a_model_ready_is_kept_whatever_is_measured() {
        let mut paces = Paces::default();
        let (here, moved) = ("0.2.2 C:\\Apps\\AtroxaBot.exe", "0.2.2 D:\\AtroxaBot.exe");
        assert!(!paces.was_ready("parakeet-unified-en", here), "nobody had it ready yet");
        assert!(paces.ready("parakeet-unified-en", here));
        assert!(!paces.ready("parakeet-unified-en", here), "known already: nothing to keep");
        assert!(paces.was_ready("parakeet-unified-en", here));
        // Ready, and nothing measured: no wait is said of that.
        assert_eq!(paces.wait(model("parakeet-unified-en"), false), None);

        // What is measured afterwards, on whatever device, leaves it be.
        assert!(paces.measured("parakeet-unified-en", pace(100, false)));
        assert!(paces.measured("parakeet-unified-en", spoken(200)));
        assert!(paces.measured("parakeet-unified-en", pace(700, true)));
        assert!(paces.was_ready("parakeet-unified-en", here));

        // Another place or another version is another program to the driver, and one model is not another.
        assert!(!paces.was_ready("parakeet-unified-en", moved));
        assert!(!paces.was_ready("parakeet-unified-en", "0.2.3 C:\\Apps\\AtroxaBot.exe"));
        assert!(!paces.was_ready("cohere-2", here));
        assert!(paces.ready("parakeet-unified-en", moved));
        assert!(!paces.was_ready("parakeet-unified-en", here), "the last one counts");
        assert_eq!(paces.wait(model("parakeet-unified-en"), true).map(|wait| wait.ms), Some(962));

        // A program without a name, or a model nobody offers: nothing to keep.
        assert!(!paces.ready("parakeet-unified-en", ""));
        assert!(!paces.ready("somebody-elses", here));
        assert!(!Paces::default().was_ready("parakeet-unified-en", ""));

        // A file from before this was kept reads as nobody having had it ready.
        let before: Paces =
            serde_json::from_slice(br#"{"cohere-2": {"took": 90, "device": "RTX 4060"}}"#).expect("reads");
        assert!(!before.was_ready("cohere-2", here));
        assert!(!before.was_ready("cohere-2", ""), "nobody is not a program");
    }

    #[test]
    fn what_is_kept_reads_back_and_a_broken_file_is_nothing() {
        let mut paces = Paces::default();
        paces.measured("cohere-2", pace(300, false));
        let written = serde_json::to_vec(&paces).expect("writes");
        assert_eq!(serde_json::from_slice::<Paces>(&written).expect("reads"), paces);
        assert!(serde_json::from_slice::<Paces>(b"{\"cohere-2\": 7}").is_err());
        let sparse: Paces = serde_json::from_slice(b"{\"cohere-2\": {}}").expect("reads");
        assert_eq!(sparse.wait(model("cohere-2"), false), None, "a figure of nothing is none");
    }
}
