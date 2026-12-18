//! Speaking instead of typing, as far as it is not sound: the settings, the models there are
//! ([`SPEECH_MODELS`]) and those on this computer ([`store`]), and what is done to the words that were heard
//! before anyone sees them ([`finish`]).
//!
//! What was said is written down on this computer. It leaves it in one case only: the user chose a provider
//! to tidy it ([`tidy`]), which is sent the words, never the sound.

mod catalog;
mod history;
mod pace;
pub mod store;
mod text;
pub mod tidy;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub use catalog::{DETECTOR, SPEECH_MODELS, SpeechModel, language_name, languages, models_for};
pub use history::{Said, SaidBefore};
pub use pace::{Pace, Paces, Wait};
pub use text::{after, finish};

use crate::{Config, Result};

/// The folder the models are kept in unless the user chose another, in `~/.atroxabot/`.
const FOLDER: &str = "speech";

/// A name or word of the user's own, and what it is heard as instead.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OwnWord {
    /// How it is written.
    pub word: String,
    /// What else is written for it, which is replaced by it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub heard: Vec<String>,
}

/// How the user speaks to the app, and through it to other programs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Speech {
    /// The [`SpeechModel`] that listens, by id. Empty: speaking is off, and nothing of it is ever loaded.
    pub model: String,
    /// The folder the models are in; empty for the app's own.
    pub folder: String,
    /// The language that is spoken, by its code; empty when it is one of several.
    pub language: String,
    /// Hear with the processor, also where a graphics card could.
    pub processor: bool,
    /// Minutes a model stays loaded after it was used; 0 for as long as the app runs.
    pub keep: u32,
    /// The keys that start dictating in any program, as `Ctrl+Space`, which they are until the user chooses
    /// others. Empty: none. They are watched only while a model is chosen.
    pub shortcut: String,
    /// Pressing them twice goes on listening until they are pressed again.
    pub hands_free: bool,
    /// The keys that paste what was said last once more. Empty: none.
    pub again: String,
    /// Put what was said where the user types; otherwise it is only copied.
    pub paste: bool,
    /// A space after what is put there, for the next words to follow on.
    pub space: bool,
    /// Sounds when it starts and stops listening.
    pub sounds: bool,
    /// Show what is heard at the bottom of the screen rather than at its top.
    pub below: bool,
    /// Leave out "uh" and words said twice.
    pub fillers: bool,
    /// Names and words to expect.
    pub words: Vec<OwnWord>,
    /// The provider that tidies what was said, by its connection's id. Empty: none, the words never leave
    /// this computer.
    pub tidy: String,
    /// The provider's model for it.
    pub tidy_model: String,
    /// Days what was dictated is kept to be found again; 0 for not at all.
    pub history: u32,
    /// A call hears with the model too, rather than through its voice provider.
    pub calls: bool,
}

impl Default for Speech {
    fn default() -> Self {
        Self {
            model: String::new(),
            folder: String::new(),
            language: "en".into(),
            processor: false,
            keep: 10,
            shortcut: "Ctrl+Space".into(),
            hands_free: true,
            again: String::new(),
            paste: true,
            space: false,
            sounds: true,
            below: false,
            fillers: true,
            words: Vec::new(),
            tidy: String::new(),
            tidy_model: String::new(),
            history: 7,
            calls: true,
        }
    }
}

impl Speech {
    /// Whether everything is as it comes, which the configuration does not write down.
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The folder the models are in.
    ///
    /// # Errors
    /// No home directory.
    pub fn models_folder(&self) -> Result<PathBuf> {
        if self.folder.is_empty() { Ok(Config::dir()?.join(FOLDER)) } else { Ok(PathBuf::from(&self.folder)) }
    }

    /// The model that listens, and its file, if it is on this computer.
    #[must_use]
    pub fn model_in_use(&self) -> Option<(&'static SpeechModel, PathBuf)> {
        let model = SpeechModel::by_id(&self.model)?;
        Some((model, store::installed(&self.models_folder().ok()?, model)?))
    }

    /// The names and words to expect, as a model is told them.
    #[must_use]
    pub fn expected(&self) -> Vec<String> {
        self.words.iter().map(|own| own.word.trim().to_owned()).filter(|word| !word.is_empty()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_are_keys_to_dictate_with_until_the_user_chooses_none() {
        // Nobody chose anything: speaking is off, and the keys wait for a model.
        let fresh = Speech::default();
        assert_eq!((fresh.model.as_str(), fresh.shortcut.as_str(), fresh.again.as_str()), ("", "Ctrl+Space", ""));
        assert!(fresh.is_default());
        // Settings written before there were any keep what they say, also when that is none.
        let none: Speech = serde_json::from_str(r#"{"model": "parakeet-unified-en", "shortcut": ""}"#).expect("reads");
        assert_eq!(none.shortcut, "");
        let silent: Speech = serde_json::from_str(r#"{"model": "parakeet-unified-en"}"#).expect("reads");
        assert_eq!(silent.shortcut, "Ctrl+Space");
        // And what the user chose is written down, so that it stays theirs.
        let written = serde_json::to_string(&none).expect("writes");
        assert_eq!(serde_json::from_str::<Speech>(&written).expect("reads"), none);
    }
}
