# Speaking instead of typing: what is built, and what is open

`docs/FEATURES.md` says what it does for the user ("Speaking instead of typing"). This file is for whoever works
on it next: how it is put together, what was decided, and what is left.

## How it is put together

| Part | Where | What |
|---|---|---|
| Settings, catalog, store | `crates/core/src/speech/` | `Speech` (the settings), `catalog.rs` (every model: repository, pinned revision, size, SHA-256, languages with their measured error, how much work it is), `store.rs` (checked downloads that go on where they stopped, removing, moving the folder), `text.rs` (hesitations and what the user wants left out go, the user's own words and signs come in), `tidy.rs` (a provider cleans the words), `history.rs` (what was dictated, for a while). |
| The engine | `crates/voice/src/hear/` | `transcribe-cpp` in a process of its own: the app started with `--hear` (`engine.rs` serves, `client.rs` is `Ears`, `wire.rs` what they say to each other, `clip.rs` the sound of one utterance, `vulkan.rs` finds Vulkan when a model is loaded rather than at link time). |
| Microphone to words | `crates/voice/src/dictation.rs` | `Dictation`: opens the microphone when somebody starts to speak and closes it 20 seconds after they are done, feeds the engine, tells `DictationEvent`s (levels, `Partial { sure, guess }`, the final text). |
| A call's hearing | `crates/voice/src/call.rs` | `Hearing` in `CallOptions`: the call writes down what its own `Ears` hear rather than asking its provider. |
| Off the drawing thread | `crates/desktop/src/speech.rs` | `Voice` runs what the shell asks (`Speak`) and tells what happened (`SpeechEvent`). |
| Other programs | `crates/desktop/src/elsewhere/` | The keys (`chord.rs`), and per system the watching, the paste, what stands before the cursor (`before.rs`, not on Linux), the other programs' sound (`quiet.rs`, Windows) and the bar's window. `pill.rs` draws the bar offscreen with the app's painter (`Renderer::draw_aside`). |
| What the user sees | `crates/desktop/src/shell/speech.rs`, `shell/voice.rs` | Speaking to the message box and elsewhere; the Dictation page and the models to choose from. |
| Every other text box | `crates/desktop/src/shell/place.rs`, `heard.rs` | `Shell::typing` says where the user types, `Shell::say_into` puts the words there. An `Editor` carries what it hears (`Editor::heard`), so whatever draws one shows it. |

## Decided

- **Off until asked.** No model in the installer, nothing at start: no thread, no process, no hook before
  a model is chosen. Keys in other programs are watched only once a model is chosen, for the keys the Dictation page
  shows: Ctrl+Space until the user chooses others, and not at all once they chose none.
- **A dictation can always be left, and no press is lost** (`shell/speech.rs`, whose module comment has
  the rules). Esc is the app's from the keys going down until the words are there, also while they are
  written or the model is loaded (`Shell::dictating_elsewhere`, followed before every wait of the event
  loop by `App::follow_speech`, so it never depends on which event came last). Keys pressed while words
  are written wait for those (`Next`). A tap is told from a hold by the times whoever watches the keys
  stamped on them (`SpeechEvent::Keys`), never by when the drawing thread got to them.
- **Looking elsewhere does not end it** (`Shell::lost_the_keyboard`, `SpeechView::away`). Who speaks to a
  text box of the app and goes to another window goes on speaking to that box: the words land where they were
  begun. The bar shows over the other program what the box would, first that it still listens and for whom
  (`STAYS`), and at the end where the words are. Esc is not taken from the other program then, since it is
  pressed there for something else and would cost what was said: the keys end it, or Esc back in the app. The
  other way round, a dictation that began in another program and ends with the app in front goes into the box
  the user is in, as the app is never pasted into. Tab with Alt or the Windows key while the keys are held
  (`Pressed::Stays`) goes on without them, and so do keys whose way up the window cannot hear any more. A
  key pressed with modifiers that dictate alone (Ctrl+Alt, then T) forgets what they began only in the first
  0.7 s (`MEANT`): later it is a paste of somebody who speaks.
- **The app's own window hears its keys too** (`Shell::own_speech_key`), and they speak to the message
  box. Keys taken from every program never reach the window, so a press is heard once; should both hear
  one, it counts once (`SAME`). On Wayland it is the only way the keys work at all, and on Windows what is
  left when the hook hears nothing. That hook is put in again when it was silent while there was input,
  also while keys count as down (`Hook::look_after`): Windows takes out a hook that was slow once.
- **A process of its own for the engine.** A model that crashes, or a graphics driver that does, ends that
  process and never the app; putting the model away frees everything by ending it.
- **The wait is this computer's** (`core/src/speech/pace.rs`). The engine says how quick it is here:
  eight seconds of silence when it loads a model (which it measures anyway, to know whether it can write
  along), and after every dictation of four seconds or more how long the words took. Speech takes about
  twice as long as silence on a graphics card (measured with Parakeet Unified on an RTX 4060: 56 ms
  against 100 ms for eight seconds; 588 against 640 on the processor), so a figure from speech stands.
  Nothing is run to fill the list: a model that never listened here is worked out from those that did.
- **The first words do not wait for the graphics driver** (`Shell::get_ready`, `Paces::ready`). A
  graphics driver does its work for a model once for every program that asks, by where that program is.
  Measured with Parakeet Unified on an RTX 4060: a copy of the app the driver had not seen was ready
  after 18 to 22 seconds, and after 1.3 from then on, also with a newer version put in its place. A
  dictation that begins meanwhile loses nothing, but its words wait that long. So the pace file also
  keeps which program (its version and where it is) last had each model ready, and one that never had
  the user's model ready loads it once as it starts: only for a model they chose, once in a run, and
  never under a call or a dictation. A new version counts as another program, since its engine may bring
  other work for the driver; a driver that was updated is not known of, and costs the wait once.
- **Two that listen are said** (`Pressed::Written`, `Shell::another_wrote`). Another dictation program
  set to the same keys hears the same press, and both write what was said: whichever put its hook in
  last hears the keys first, so it is chance which of them writes, or both. The app cannot settle that
  and takes nothing away. On Windows, where the hook is told which keys a program pressed rather than a
  keyboard, it says so once in a run, as a notice: when, from a dictation's beginning until two seconds
  after its words are there, another program pastes (Ctrl+V, Shift+Insert) or types a character
  (`Watcher::written`). Nothing else of what a program presses is looked at, and nothing while nobody
  dictates. A character a program types never counts as one of the user's keys.
- **The words are fitted to what stands before them** (`elsewhere::before`, `speech::placed`). At the
  moment words are put in another program it is asked for the few characters before the cursor (eight
  at most: enough to see a sentence end behind a space, a quote and a bracket), the way a
  screen reader asks: UI Automation on Windows (`windows/before.rs`), Accessibility on macOS
  (`macos/before.rs`, with the permission the paste needs). A plain text field of Windows' own tells UI
  Automation no cursor, measured also from another process: it is sent the `EM_` messages it has always
  answered. Never a field typed blind, never a terminal (its cursor is where the program in it left it),
  never the app itself, for 0.3 s at most, and nothing is kept. Only before the cursor: what a web page
  said stood after it was wrong for an empty field. A browser tells of a page only once somebody asked,
  so the program is asked once as a dictation begins (`Speak::Expect`) and has by the time the words are
  there. Where nothing is seen (`Before::Unseen`: a text's beginning, or a program that does not say) the
  user's own switch decides as it did, and three dictations in a row come out the same either way. Hex
  has the space as an experiment, on macOS only.
- **A paste is known to have happened** (Windows: `elsewhere/windows/promise.rs`, whose module comment
  is the rule book). The words are promised to the clipboard, not put on it (`SetClipboardData` with
  nothing: delayed rendering), so Windows asks for them when a program reads them and says which window
  has the clipboard open. After Ctrl+V one of three things is known. The program the keys went to read
  them (its window's process, the one of whatever in it has the keys, or the app inside the Store's
  frame): the old clipboard is back once it closed the clipboard, no sooner than the 0.5 s it always
  was (3 s for Remote Desktop), since a window onto another computer reads when the clipboard changes
  and pastes later. Nobody read them for a second more: nothing was pasted, the words stay on the
  clipboard as they were heard and the bar says so. Or something else read first (a clipboard manager
  that reads everything, a console, whose window is not its reader's): a promise tells once, so there the
  fixed wait is all there is, as before. Whether anything was copied since is known by who owns the
  clipboard. Measured: a second thread, and the text fields of another process told to paste (plain,
  .NET, rich text: each read as the program's); nothing on this computer read the words by itself in
  1.1 s. Handy calls its own version "reliable paste"; macOS and Linux still wait a fixed time.
- **A sentence that goes on gets no capital** (`speech::fitted`, also in the message box:
  `Composer::dictated`, and in what shows while it is said: `Shell::live_words`). A model begins
  everything it hears with a capital. Where the line before the cursor ends in a letter, a comma or a
  semicolon (behind spaces and what closes a quote or a bracket), that capital goes; after anything else,
  and wherever nothing was seen, it stays: in doubt the words are as they were heard. A capital that is
  the word's own stays everywhere: "I", one of the user's names, a word with a second capital or a digit,
  a single letter, an English day or month, a word that has its capital again further on, and every
  first word in German (and where German is recognised among several languages). The known price: a
  name the app has no way to know ("Berlin" after "and") loses its capital until it is one of the
  user's words. There is no switch for it.
- **A line break is said** (`Speech::breaks`, `speech::finish`; off until the user wants it). The words
  are those the systems' own dictation takes (`BREAKS`), in the language that is spoken and in English.
  The break takes their place: a comma the model wrote before them goes, a sentence that ended with them
  ends before them, what follows begins with a capital. After an article they are what is spoken of
  ("add a new line") and stay. Whoever tidies the text is told to keep them, and those around it are put
  back (`speech::framed`). In a terminal a line break is the key that runs what stands there
  (`Before::Prompt`: known by its window on Windows, its program on macOS, its window class on X11), so
  there it is written as a space: nothing the user says presses Enter.
- **Other programs are quiet while the user speaks** (`Speech::quiet`, `elsewhere/quiet.rs`,
  `elsewhere/windows/quiet.rs`, whose module comments are the rule book; Windows only). A microphone hears
  what the speakers play. For as long as it listens to a dictation (`Shell::quiets`), each program that
  plays as the user begins is put at a fifth of its own volume in the system's mixer, over a tenth of a
  second, and brought back over a whole one: neither is a jolt. *Paused* asks the system's media
  controls to pause what they play and to play it again after, and lowers the rest. The app's own sound
  is never touched (its clicks say when it listens), nor a program that is muted, and a volume somebody
  else moved meanwhile is theirs: it is left where they put it, as is something they started or stopped
  themselves. A thread of its own does it, started with the first dictation that wants it. Windows
  remembers a program's volume, so what is lowered is written down first (`speech::Lowered`,
  `speech-quiet.json`) and the note goes when it is back: an app that finds one as it starts ended badly
  before, and puts back what still stands as a lowering leaves it (`left_low`), never a volume the user
  set since. Measured on 19 December with Spotify playing and a tone nobody hears: both at a fifth, both
  back, also by the note; paused, the media controls said it played again after. The interfaces are
  called by hand (`windows/com.rs`): no dependency.
- **The catalog is data.** A model is a row of `SPEECH_MODELS`; which three stand in front for a language
  comes from its numbers (`models_for`), never from a list by hand. Of two that get as many words wrong,
  the one whose text is tied to the sound (a transducer or CTC model, `SpeechModel::steady`) stands before
  one that writes like a language model and so may add or repeat words, and only then the smaller one:
  for English that is Parakeet Unified before Cohere Transcribe 2 Nano (3.99% and 4.05% of 647 sentences,
  which is no difference), as Handy and Hex have it too.
- **A listed word never costs what was said** (`leant` in `hear/engine.rs`). A Parakeet model leans
  towards the user's words while it writes: the engine gives every piece of a listed word after its first
  three logits, and takes them back from every other piece until the word is finished. So it is held to
  what it began. Measured with Parakeet Unified: with `antigravity.json` listed, "Antigravity and Grok
  are hands-on accounts" was written as "Antigravity." and nothing more, `thread.rs` made a full stop of
  the comma after "thread", and with "Open a new tab" listed "open a new thread" was written as the tab.
  What it finished it is not held to, so every word is listed with its leading parts ("Open", "Open a",
  "Open a new"; `antigravity`): in 34 sentences by two voices nothing was cut off or rewritten any more,
  and single names were put right as before. The price: the model no longer writes the rest of such a
  name by itself (`speech-pace.json` for "speech paste"); `text.rs` does afterwards, where the letters
  are close.
- **A session's words are not told to the model.** Tried on 19 December with the names, files and
  identifiers of this project as the list. The model only finishes a word it began itself, so it put
  right what an agent reads without trouble ("DeepSeq", "silro") and never what loses the meaning ("when
  it" for winit, "CERT" for serde); and looking for a session's identifiers in what was written rewrote
  plain speech ("the pointer is rendered" as "the Painter is Renderer"). A name that matters goes into
  the user's own words once, and stays.
- **The app is no other program.** Its own boxes were pasted into like another program's until 21 December:
  the bar stood over the screen and the words did not arrive. Now the keys speak to whichever box the user
  types in, and the words are put into it. A new box needs a `Place`; a box that hides what is typed, or
  holds a key, is `Typing::Hidden` and takes none, since what is dictated is kept for a while and may be
  tidied by a provider.
- **A person speaks, a person sends.** Dictated text lands in the message box or where the user types.
  Nothing sends it, which keeps the hands-on accounts inside their terms; the tidying is never offered
  for those accounts either.
- **The folder is the user's**, and the models move along with it.
- **No cloud speech to text for dictation.** Fish Audio and ElevenLabs stay what a call hears and speaks
  through.

## What a build needs

CMake and a C++ compiler everywhere; on Windows and Linux the Vulkan SDK's headers, `glslc` and the
SPIR-V headers (`.github/workflows/ci.yml` has the exact steps). `.cargo/config.toml` gives the engine's
build the static C runtime and keeps it from being tuned to the computer it is built on.

## Open

- **Knowing when somebody on a call is done.** A call hears through the engine (`Hearing` in `call.rs`:
  ears of its own, one utterance at a time; the dictation's model is put away meanwhile, `Speak::Rest`),
  but still ends a turn after a fixed silence. Smart Turn v3.2 would know better
  (`handy-computer/smart-turn-v3.2-gguf`, 10.7 MB). Speaking still needs a provider, so the phone still
  needs a key.
- **macOS and Linux on a real desktop.** `elsewhere/macos.rs` and `elsewhere/linux.rs` compile and pass
  their unit tests in CI, and were never run: the hot keys, the paste, the bar's window, asking what
  stands before the cursor (`macos/before.rs`), Wayland's `atroxabot --dictate`.
- **Echo.** Nothing cancels what the speakers play. Other programs are lowered while the user dictates on
  Windows; macOS and Linux have nothing for it yet (macOS gives a program no say over another's volume:
  it would be the system's own, or pausing through its media keys), and a call's own voice is not helped
  by it.
- **V on another keyboard layout** (macOS): Cmd+V is pressed by the key's place, which is wrong on Dvorak.
