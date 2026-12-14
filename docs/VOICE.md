# To do: hearing on this computer (local speech to text)

Status: **nothing built, nothing installed.** Decided 14 December 2026: the engine is `transcribe.cpp`
(C++), tried first and alone; no pure-Rust engine is compared beside it unless step 1 fails.

Today the app hears only through a voice provider (Fish Audio or ElevenLabs), and only in a call. That
costs money for what a local model does for free, so almost nobody will have it. This plan gives the app
ears of its own.

## What it gives

1. **A microphone in the message box.** While the box is empty the send button is a microphone. Speak,
   and the words appear in the box as they are said. Nothing is ever sent by itself.
2. **Calls hear locally.** A call's hearing then costs nothing. Speaking still needs a provider, so the
   phone still needs a key (`Shell::can_call`).
3. **Maybe later: dictate anywhere.** Hold a key in any program, speak, and the text is pasted there.
   This is what would replace a separate dictation app, and what makes the download worth its space.
   Whether it fits the product is not decided: decide after step 2 was used for a week.

## Rules

- **Off until asked.** No model in the installer. Nothing is downloaded until the user clicks
  *Download* in Settings, Voice, where each model shows its size and has *Remove*.
- **A download is checked** the way a release is (`core/src/update.rs`): a pinned revision, its size and
  its SHA-256. Anything else is thrown away.
- **Sound stays here.** With the local engine no audio leaves the computer. Fish Audio and ElevenLabs
  stay a choice on the same page, never the default.
- **A person speaks, a person sends.** Text lands in the message box; the user sends it. That keeps the
  hands-on accounts (Antigravity, Grok Build) inside their terms.
- **One dependency**, with its `# why:`, inside `crates/voice` only, behind the function that exists:
  `provider::transcribe(config, pcm_16k_mono)`. The desktop crate never sees the engine.
- **An idle app pays nothing.** The model is loaded at the first word and dropped a while after the last
  (as `shell/warm.rs` does for an account's process).

## The engine

`transcribe.cpp` (crate `transcribe-cpp` 0.6.0, MIT; the engine under Hex and Handy). It reads GGUF
models, runs on Vulkan (Windows, Linux) or Metal (macOS) with the processor as fallback, writes while
one talks (`session.stream`: `feed`, `finalize`), and wants 16 kHz mono, which `crates/voice` already
makes. Its voice detection is Silero 6.2, 1.2 MB.

Models, two or three and no catalog:

| Model | For | On disk |
|---|---|---|
| Parakeet Unified English (Q8) | English, writes while you talk | 731 MB (Handy's list) |
| Parakeet TDT v3 | 25 European languages | to measure |
| Whisper large-v3-turbo | everything else | 1 to 1.6 GB (to measure) |

## What a build needs

- **This computer:** CMake, which is missing. The owner installs it: `scoop install cmake` (gone again
  with `scoop uninstall cmake`). The C++ compiler (Visual Studio 18) and the Vulkan SDK (1.4.363.0) are
  there.
- **CI** (`.github/workflows/ci.yml`): CMake on the three runners, the Vulkan SDK on Windows and Linux.
- **Not known yet:** whether scoop's CMake (4.5.1) finds Visual Studio 18. If not: `scoop install ninja`
  and build with Ninja.

## Steps

**1. Proof, thrown away afterwards.** On a branch: an ignored test in `crates/voice` that reads a WAV
file, and one that listens to the microphone. Write the numbers into this file:

- a clean build's time, and how much larger the program gets (16.8 MB in 0.1.22);
- the model on disk, memory while loaded, time to the first word and to the final text, on the graphics
  card and on the processor alone;
- ten of the owner's own sentences, in each language he dictates in, beside Hex on the same recording;
- a green CI on all three systems.

Before going on, read and note here: the licence of the engine and of each model, and whether the
published crate is as good as Hex's own copy, which carries five patches of theirs.

Stop here if it does not build on one of the three systems, or hears worse than Hex.

**2. In the app.**

- Settings, Voice: *Hearing* (this computer, Fish Audio, ElevenLabs) and *Speaking* (a provider), with
  the models as rows: size, *Download* with its progress, *Remove*.
- The model store in `crates/core`: `~/.atroxabot/models/`, a download that goes on where it stopped,
  the checks above.
- The microphone in the message box: click or hold to talk, Escape throws the words away.
- Calls hear through the same engine.
- README (feature, storage table), a snapshot scene, the costs test before and after.

**3. Dictate anywhere** (only if decided). A key for the whole system and a paste into the program in
front. Windows first, where the tray already keeps the app running. macOS asks the user for a
permission; Wayland may not allow it at all: find out before promising it.

## Left out

A local speaking voice, recording meetings, an LLM that tidies what was said, a large catalog of
models, echo cancellation.

## To ask the owner

- Which languages he dictates in: that picks the first model.
- Whether models may live in a folder he chooses (they are large).
