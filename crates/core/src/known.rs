//! The models each account offers, kept from one start of the app to the next.
//!
//! An account says what it offers only once its binary has answered, a moment after the app opened. Until
//! then a session's model is called what it was called the last time: this is for showing only, and what
//! an account says replaces it.

use std::{collections::HashMap, fs};

use serde::{Deserialize, Serialize};

use crate::{Config, Result, config::write_private};

/// The file they are kept in.
const FILE: &str = "models.json";

/// A model an account offered.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KnownModel {
    /// What the account calls it, which is what a session keeps: an alias (`fable`) or a full name.
    pub value: String,
    /// The full name of the model it stands for; empty when that is its value.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub full: String,
    /// Its name, as the app shows it.
    pub name: String,
    /// The efforts it takes, weakest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub efforts: Vec<String>,
    /// The effort it thinks at unless told otherwise; empty when the account does not say.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub usual: String,
    /// An earlier version of a model that is offered too.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub earlier: bool,
}

/// What each account offered, its default first, by connection id.
pub type KnownModels = HashMap<String, Vec<KnownModel>>;

/// What the accounts offered when the app last ran. Nothing when it was not kept, or cannot be read.
#[must_use]
pub fn load_models() -> KnownModels {
    let read = || serde_json::from_slice(&fs::read(Config::dir().ok()?.join(FILE)).ok()?).ok();
    read().unwrap_or_default()
}

/// Keeps what the accounts offer for the next start.
///
/// # Errors
/// No home directory, or any I/O failure.
pub fn save_models(models: &KnownModels) -> Result<()> {
    write_private(&Config::dir()?.join(FILE), &serde_json::to_vec(models)?)
}
