//! What becomes of the sound other programs play while the user dictates ([`Quiet`]), and the note of what
//! was lowered for it ([`Lowered`]).
//!
//! A system remembers how loud a program is. Should the app end badly while it has others lowered, they
//! would stay low for good: so which were lowered, and how loud each was, is written down before they are,
//! and the file is gone again as soon as they are back. An app that finds the file as it starts puts them
//! back first.

use std::fs;

use serde::{Deserialize, Serialize};

use crate::config::write_private;
use crate::{Config, Result};

/// The file it is kept in.
const FILE: &str = "speech-quiet.json";
/// No more programs than this are read from it.
const MOST: usize = 256;

/// What becomes of the sound other programs play while the user dictates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Quiet {
    /// It stays as it is.
    Stays,
    /// It is lowered, and comes back after.
    #[default]
    Lower,
    /// What can be paused is, and plays again after; the rest is lowered.
    Pause,
}

impl Quiet {
    /// All of them, in the order they are offered.
    pub const ALL: [Self; 3] = [Self::Stays, Self::Lower, Self::Pause];

    /// What it is called, after "other sound".
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Stays => "Stays as it is",
            Self::Lower => "Is lowered",
            Self::Pause => "Is paused",
        }
    }
}

/// The programs whose sound is lowered right now: what the system remembers each one's volume by, and how
/// loud it was, from 0 to 1.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Lowered(pub Vec<(String, f32)>);

impl Lowered {
    /// Whether there is such a note: an app ended while it had others lowered.
    #[must_use]
    pub fn left() -> bool {
        Config::dir().is_ok_and(|folder| folder.join(FILE).exists())
    }

    /// The note, if there is one that can be read. Volumes that are none are left out.
    #[must_use]
    pub fn load() -> Option<Self> {
        let written = fs::read(Config::dir().ok()?.join(FILE)).ok()?;
        Some(Self::read(&written))
    }

    /// What `written` says was lowered: nothing where it says nothing that can be read.
    fn read(written: &[u8]) -> Self {
        let Self(mut programs) = serde_json::from_slice(written).unwrap_or_default();
        programs.retain(|(name, was)| !name.is_empty() && was.is_finite() && (0.0..=1.0).contains(was));
        programs.truncate(MOST);
        Self(programs)
    }

    /// Writes the note.
    ///
    /// # Errors
    /// No home directory, or the file cannot be written.
    pub fn save(&self) -> Result<()> {
        write_private(&Config::dir()?.join(FILE), &serde_json::to_vec(self)?)
    }

    /// Takes the note away: everything is as it was.
    pub fn forget() {
        if let Ok(folder) = Config::dir() {
            let _ = fs::remove_file(folder.join(FILE));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_is_read_back_and_what_is_no_volume_is_left_out() {
        let lowered = Lowered(vec![("a player".to_owned(), 0.8), ("a browser".to_owned(), 1.0)]);
        let written = serde_json::to_vec(&lowered).expect("writes");
        assert_eq!(Lowered::read(&written), lowered);
        let hostile = br#"[["", 0.5], ["loud", 7.0], ["low", -1.0], ["fine", 0.25]]"#;
        assert_eq!(Lowered::read(hostile), Lowered(vec![("fine".to_owned(), 0.25)]));
        for nothing in [&b"{"[..], b"", b"null", br#"[["x"]]"#, br#"{"a": 1}"#] {
            assert_eq!(Lowered::read(nothing), Lowered::default());
        }
        let many: Vec<(String, f32)> = (0..1_000).map(|at| (format!("p{at}"), 0.5)).collect();
        assert_eq!(Lowered::read(&serde_json::to_vec(&many).expect("writes")).0.len(), MOST);
    }

    #[test]
    fn other_sound_is_lowered_until_the_user_says_otherwise() {
        assert_eq!(Quiet::default(), Quiet::Lower);
        let written = serde_json::to_string(&Quiet::ALL).expect("writes");
        assert_eq!(written, r#"["stays","lower","pause"]"#);
        assert_eq!(serde_json::from_str::<Vec<Quiet>>(&written).expect("reads"), Quiet::ALL);
        assert!(Quiet::ALL.iter().all(|quiet| !quiet.label().is_empty()));
    }
}
