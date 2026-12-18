//! Hearing on this computer: what the microphone records becomes text without leaving it.
//!
//! The engine (`transcribe.cpp`) runs in a process of its own: the app started once more, with
//! [`ARGUMENT`]. A model and its graphics driver are a lot of C++ that stops the process it runs in when
//! something is wrong, and no session may go down with it. It also makes putting a model away certain: the
//! process ends, and every byte it held, on the graphics card too, is free.
//!
//! [`Ears`] is the app's side: it starts that process when somebody speaks, sends it the sound, starts it
//! again without the graphics card when it fell over (with everything said so far, so nothing is lost), and
//! ends it when it was not needed for a while. `engine` is the other side, `wire` what they say to each other.

mod client;
mod clip;
mod engine;
#[cfg(not(target_os = "macos"))]
mod vulkan;
mod wire;

use std::path::PathBuf;

pub use client::{Ears, Heard};
pub use engine::serve;

/// The argument the app starts itself with to be the process that hears. It is the first and only one.
pub const ARGUMENT: &str = "--hear";

/// The rate of the sound [`Ears::audio`] takes, in samples a second.
pub const RATE: u32 = 16_000;

/// A model to hear with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Model {
    /// Its file.
    pub file: PathBuf,
    /// The file of the small model that tells speech from anything else, where it is there.
    pub detector: Option<PathBuf>,
    /// Use the processor, also where the graphics card could.
    pub processor: bool,
    /// How long it stays loaded after it was last used, in seconds; none for as long as the app runs.
    pub keep: Option<u64>,
}

/// How somebody is listened to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listen {
    /// The language they speak, by its code (`"nl"`). Empty: the model finds out, or knows only one.
    pub language: String,
    /// Names and words to expect, most important first. Models that cannot be told ignore them.
    pub words: Vec<String>,
    /// Say what was heard so far while they speak ([`Heard::Partial`]), where the computer is fast enough.
    pub live: bool,
}

/// Why this computer cannot hear by itself, if it cannot: the engine needs a processor of 2013 or newer.
#[must_use]
pub fn unable() -> Option<&'static str> {
    #[cfg(target_arch = "x86_64")]
    let able = is_x86_feature_detected!("avx2")
        && is_x86_feature_detected!("fma")
        && is_x86_feature_detected!("f16c")
        && is_x86_feature_detected!("bmi2");
    #[cfg(not(target_arch = "x86_64"))]
    let able = true;
    (!able).then_some("This computer's processor is too old for speech models: they need AVX2.")
}
