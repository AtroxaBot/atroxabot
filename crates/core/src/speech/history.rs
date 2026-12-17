//! What was dictated, kept for a while so that nothing said is lost: where it was pasted may have been the
//! wrong place.

use std::fs;

use serde::{Deserialize, Serialize};

use crate::config::write_private;
use crate::{Config, Result, unix_now};

/// The file it is kept in.
const FILE: &str = "speech.json";
/// At most this many are kept.
const MOST: usize = 500;

/// One dictation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Said {
    /// What was written.
    pub text: String,
    /// When, in seconds since 1970.
    pub at: u64,
}

/// What was dictated before, the newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SaidBefore(pub Vec<Said>);

impl SaidBefore {
    /// What is kept. Nothing when nothing is, or it cannot be read.
    #[must_use]
    pub fn load() -> Self {
        let read = || serde_json::from_slice(&fs::read(Config::dir().ok()?.join(FILE)).ok()?).ok();
        read().unwrap_or_default()
    }

    /// Adds `text`, and leaves out what is older than `days`. With no days nothing is kept at all.
    pub fn add(&mut self, text: &str, days: u32) {
        self.0.insert(0, Said { text: text.to_owned(), at: unix_now() });
        self.forget(days);
    }

    /// Leaves out what is older than `days`.
    pub fn forget(&mut self, days: u32) {
        let oldest = unix_now().saturating_sub(u64::from(days) * 86_400);
        self.0.retain(|said| days > 0 && said.at >= oldest && !said.text.is_empty());
        self.0.truncate(MOST);
    }

    /// Keeps it; with nothing to keep, the file goes.
    ///
    /// # Errors
    /// No home directory, or any I/O failure.
    pub fn save(&self) -> Result<()> {
        let file = Config::dir()?.join(FILE);
        if self.0.is_empty() {
            return match fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            };
        }
        write_private(&file, &serde_json::to_vec(self)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_said_is_kept_for_as_long_as_asked() {
        let mut before = SaidBefore(vec![Said { text: "long ago".into(), at: 5 }]);
        before.add("first", 7);
        before.add("second", 7);
        assert_eq!(before.0.iter().map(|said| said.text.as_str()).collect::<Vec<_>>(), ["second", "first"]);
        before.add("", 7);
        assert_eq!(before.0.len(), 2, "nothing is not kept");
        for _ in 0..MOST {
            before.add("again", 7);
        }
        assert_eq!(before.0.len(), MOST);
        before.forget(0);
        assert!(before.0.is_empty());
    }
}
