# For developers

Building AtroxaBot, how its code is laid out, what it keeps on disk and how a release is made.


## Build

```sh
cargo run --release -p atroxabot      # the app; binary name: atroxabot
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

On Windows the C runtime is linked into the exe (`.cargo/config.toml`), so the app starts on a PC without
the Visual C++ Redistributable.

The speech engine (`transcribe-cpp`) is C++ that the build compiles: it needs **CMake** and a C++
compiler, and on Windows and Linux the **Vulkan SDK** (its headers, `glslc` and the SPIR-V headers; on
Debian and Ubuntu `libvulkan-dev glslc spirv-headers`). The app does not link Vulkan: it looks for it when
a model is loaded, and hears with the processor where there is none. To hear a recording the way the app
does, with what everything took:
`cargo run --release -p atroxabot-voice --example hear -- <model.gguf> --talk --partials <file.wav>`.

CI (`.github/workflows/ci.yml`) spends as little as it can: it checks what lands on main (not a change
that only touches the documentation) and builds a tag, and never runs for a push to a branch. A branch
is checked when you ask, on one system where one is enough:
`gh workflow run ci.yml --ref <branch> -f os=macos-latest` (or `ubuntu-latest`, `windows-latest`, `all`).

To look at the design without opening the app, draw every screen offscreen in every theme:
`ATROXABOT_SNAPSHOTS=<folder> cargo test -p atroxabot snapshots -- --ignored`. A theme or a few scenes only:
`ATROXABOT_SNAPSHOT_THEMES=black,ocean` and `ATROXABOT_SNAPSHOT_SCENES=session,welcome`. What moves is drawn on
its way (`shell/motion_scenes.rs`): a film of frames, of which a few are saved.

The snapshots draw offscreen and never touch a window's surface. After a change of wgpu or winit, say on
Windows that the app still opens: `cargo test -p atroxabot a_window_that_is_never_shown -- --ignored` makes
a window that is never shown, draws to it, resizes it and draws again.

To look at diagrams without opening the app, draw a folder of `.mmd` files as sheets in every theme
(the crate's own are in `crates/diagram/samples`):
`ATROXABOT_DIAGRAMS=<folder> ATROXABOT_SNAPSHOTS=<folder> cargo test -p atroxabot gallery -- --ignored --nocapture`.
A new kind of diagram is a module in `crates/diagram/src` with a `parse` that `lib.rs` calls, and
samples beside the others; what it costs to lay out is said by
`cargo test --release -p atroxabot-diagram costs -- --ignored --nocapture`.

To measure what a frame costs (the time to build it, what it allocates, how many times over it covers the
window, what the GPU needs for it) in a short session, a day's and one of tens of megabytes:
`cargo test --release -p atroxabot costs -- --ignored --nocapture --test-threads=1` (`shell/perf.rs`). Its
`costs_in_a_window` (Windows) says what the same costs in a real window, off the screen, with the driver's part
in it, and what starting the renderer takes. What a save writes is measured by
`cargo test --release -p atroxabot-core saving_a_turn_writes_only_the_turn -- --ignored --nocapture`.

## Layout

| Crate | Purpose |
|---|---|
| `crates/cli` (`atroxabot-cli`) | What the transports below share, whatever their protocol: starting a binary as published, never a `.cmd`/`.bat` (`launch.rs`); the one place where all that runs for an agent is started (`start.rs`); writing to a running one, reading its lines and ending it (`process.rs`); the end of its stderr, to say why it stopped (`stderr.rs`); reading JSON that may lack a field or hold another kind (`json.rs`). Dependency: `serde_json`. |
| `crates/claude-agent` (`atroxabot-claude-agent`) | Rust port of the Claude Agent SDK's transport and control protocol. Dependencies: `serde_json` and `crates/cli`. |
| `crates/codex` (`atroxabot-codex`) | Drives the installed Codex CLI through `codex app-server`: the handshake, threads and turns as a state machine without I/O (`machine.rs`), its messages (`parse.rs`), the process (`session.rs`), finding the binary (`cli.rs`). Dependencies: `serde_json` and `crates/cli`. |
| `crates/acp` (`atroxabot-acp`) | The Agent Client Protocol with an agent's installed binary, in the accent of each (`Dialect`: Antigravity, Grok Build): the handshake, sessions and turns as a state machine without I/O (`machine.rs`), its messages (`parse.rs`), the process (`session.rs`), finding and starting a binary (`process.rs`). Dependencies: `serde_json` and `crates/cli`. |
| `crates/antigravity` (`atroxabot-antigravity`) | Drives the installed Antigravity CLI through `agy acp`, on `crates/acp`: finding `agy`, its command line and its account folders (`cli.rs`). |
| `crates/grok` (`atroxabot-grok`) | Drives the installed Grok Build CLI through `grok agent stdio`, on `crates/acp`: finding `grok`, its command line, its account folders (`GROK_HOME`) and what `grok models` says. |
| `crates/mcp` (`atroxabot-mcp`) | A small MCP client (stdio and Streamable HTTP): lists a server's tools and calls them. Dependencies: `serde_json`, `ureq` and `crates/cli`. |
| `crates/core` (`atroxabot-core`) | Agents, sessions and their storage; the API client (Anthropic's Messages in `messages.rs`, OpenAI's Responses in `openai.rs`, Chat Completions in `completions.rs`, with what is DeepSeek's own in `deepseek.rs`); the agent loop and its tools (`engine.rs`, `tools.rs`, and `pattern.rs`, the regular expressions `search` reads); the Claude Agent and Codex engines (`claude.rs`, `codex.rs`), and the engine of the agents of the protocol (`acp.rs`) with what is Antigravity's and Grok's own (`antigravity.rs`, `grok.rs`), and an MCP server's form as questions on the app's card (`elicit.rs`); usage statistics (`stats.rs`); git through the `git` CLI (`git.rs`, with how a branch stands against its remote in `git/standing.rs` and the pages of a host in `git/web.rs`); the sessions' worktrees and their cleaning up (`worktree.rs`); an agent's notes, its own and each project's (`notes.rs`); an agent's lead: its prompt, its tools and what they return, and the news it is woken with (`lead.rs`); pictures read and made small enough for a model (`picture.rs`); updating the app from a signed release (`update.rs`); the skill library and its repositories (`skills/`: `fetch.rs` gets a repository, `archive.rs` unpacks GitHub's `.tar.gz`, `scan.rs` reads what it offers, `loaded.rs` which skills a conversation holds). No GUI. |
| `crates/diagram` (`atroxabot-diagram`) | Diagrams from Mermaid's text, without a GUI and without dependencies: `lib.rs` finds the kind and hands the lines to its reader; one module per kind (`flowchart.rs`, `sequence.rs`, `state.rs`, `class.rs`, `entity.rs`, `gantt.rs`, `timeline.rs`, `journey.rs`, `mindmap.rs`, `pie.rs`, `xychart.rs`, `quadrant.rs`, `gitgraph.rs`) reads its syntax leniently and lays itself out into a `Scene` (`scene.rs`: boxes, convex shapes, lines, slices of a ring and words, painted by role, never by colour); `graph.rs` lays out boxes joined by lines in layers (cycles, groups, ports, routes); `look.rs` is the look they share, `note.rs` the notes that stand beside a state or a class, `rows.rs` the rows a timeline and a journey go on over; `text.rs` is what their syntaxes share. `samples/` holds a corpus of diagrams, which the tests read whole and cut off anywhere. |
| `crates/voice` (`atroxabot-voice`) | Hearing on this computer (`hear/`: the engine in a process of its own, which is the app started with `--hear`, so that a model that fails takes nothing with it; `dictation.rs`: the microphone to words, as they are said), short sounds (`cue.rs`); Fish Audio and ElevenLabs speech-to-text and text-to-speech, voice-activity detection, the call loop, and audio devices (`cpal`). |
| `crates/desktop` | The app (`atroxabot`): winit window, wgpu renderer, text engine, immediate-mode UI. |

Every engine reports a turn as the same `AgentEvent`s (`core/src/engine.rs`), and `Session::apply` turns
those into the saved transcript, so the app shows a Claude session, a Codex session, an Antigravity or Grok
session and an API session the same way.

`crates/desktop/src`:

- `gpu.rs` + `shader.wgsl`: one instanced pipeline, one draw call per frame. A picture that is open has a
  texture of its own for as long as it is drawn (`ImageAtlas::opened`), a quad kind like the others.
- `text.rs`, `font.rs`, `raster.rs`: text. `markdown.rs` → `doc.rs`: laid-out Markdown.
- `diagram.rs`: a diagram's `Scene` made ready for the painter once (`Picture`) and drawn in the
  theme's greys and its eight colours for parts (`Palette::chart`), as lines with round ends and convex
  shapes: two quad kinds of the one pipeline. Lines are never thinner than at the diagram's own size,
  however small it is shown.
- `veil.rs`: what streamer mode hides in a text; `text.rs` lays it out as dots.
- `paint.rs`, `ui.rs`: drawing and widgets, and the springs that everything that moves is on
  (`Ui::spring` for a share, `Ui::glide` for a place, `Ui::blend` for a colour). `tip.rs`: what shows when the mouse rests on something, a
  line or a card with a figure (a bar or a ring). `orb.rs`: the agents' faces.
- `logo.rs`: the app's own mark (three bodies in a line) and the platforms' marks, from the outlines in
  `assets/logos/`.
- `tray.rs`: what closing the window does, and the Windows tray icon, through Win32 directly: it is
  also what Windows shows a notification through. `notice.rs`: what a notification says and when one
  is worth showing; `platform.rs` hands it to macOS and Linux, and keeps the computer awake.
- `cores.rs`: keeping cores free of what agents run. All of that is started with `atroxabot_cli::spawn`, which
  tells it of each process; anything new that runs for an agent has to be started there too.
- `shell/`: the screen. `sidebar.rs`, `thread.rs`, `steps.rs` (the steps that fold into a line), `change.rs` (an edit call as the lines of a diff),
  `find.rs` (finding text in the conversation), `composer.rs`, `queue.rs`, `limits.rs` (what a session
  does when its account runs out), `plan.rs` (when an account is asked where its limits stand), `balance.rs` (what an API provider's account
  has left, where it tells), `warm.rs`
  (how long an account's process outlives the look at its session),
  `lead.rs` (what an agent's lead asks for and is told, and what of it is the user's to decide), `lead_models.rs`
  (which provider, model and effort it means by a name), `lead_apart.rs` (which session it means, who else is at
  work in a folder, and which files a turn edited), `lead_page.rs`
  (how its page shows its sessions: the board, the lines, the cards and the side panel's list),
  `question.rs`, `menu.rs`, `panel.rs`, `picture.rs`, `spotlight.rs`,
  `stats.rs`, `agent_form.rs`, `settings.rs` (the settings' frame and its simpler pages), `group.rs` (the rows and
  sheets every one of its pages is made of), `providers.rs`, `skills.rs`, `worktrees.rs`, `update.rs` (the
  app's version and its update button), `call.rs`, `widgets.rs`.
- `speech.rs`: what speaking needs done off the drawing thread: the process that hears, the downloads,
  the tidying, the paste. `elsewhere/`: dictating in other programs, per system (`windows.rs`, `macos.rs`,
  `linux.rs`): the keys that work everywhere (`chord.rs`), the paste, and the window of the bar; `pill.rs`
  draws that bar with the app's own painter, offscreen. `shell/speech.rs` is what happens when the user
  speaks, `shell/place.rs` which text box of the app they speak to, `heard.rs` how such a box shows it, and
  `shell/voice.rs` the settings' Dictation page with the models to choose from.
- `app.rs`: events, threads, engines.

`docs/`: the app's icon and the screenshots the README shows, made from the snapshot scenes
(`shell/snapshot.rs`, drawn with `ATROXABOT_SNAPSHOT_SCALE=2`) by the website's `npm run shots`.

`packaging/`: what a release is made with: the Windows installer's script and icon (`windows/`), the
macOS bundle's `Info.plist`, the Linux launcher entry and `install.sh`, the release key's public half
(`update-key.pub`), `release.sh` (makes a version) and `manifest.sh` (signs a release).

The app redraws only when something changes. A working agent's glowing face is drawn at 30 frames a second
or a little more, on whole refreshes of the screen, not at every refresh of a fast one, and what agents say
asks for a frame at 60 a second (30 for a session that is not the one shown), not for one at every arrival;
what scrolls or eases is drawn at every refresh. A frame costs what is on screen, not what the session holds:
of a conversation only the entries in view are worked on, the others are their measured height
(`shell/thread.rs`), and what is summed up from a session (its task list, what it used) is worked out when it
changes. A long conversation is measured a little a frame after it opens, and a session that is not looked
at, with no process and nothing waiting, gives its messages back after half an hour (`shell/warm.rs`);
opening it reads them again. The window is cleared to its own colour, every quad is cut to its clip before
it is shaded, and a large surface's shadow is drawn only where it shows (`Painter::shadow_under`). A frame that
came out as the one the window shows (the mouse moved over nothing) is not handed to the GPU at all, and the
next waits for the screen's next refresh (`Frame::Same`). Short texts keep their layout from frame to frame
(`GlyphAtlas::label`), and a reply that grows is read again only from its last blocks on
(`markdown::Document`). Vulkan is asked alone for a GPU, and the other backends only when it has none: each
loads a driver of its own, which is most of what starting the app takes. A window that
cannot be seen (minimised, in the tray, or covered where the platform says so) is not drawn at all. A window
without the keyboard is drawn for whoever may be watching it, not working in it (`sight.rs`): at most thirty
times a second while the mouse is elsewhere, and, on Windows, which goes on composing a window that lies
under others and never says so, once a second while the windows above cover all of it (they are measured
four times a second, only while there is something to draw). When the
system asks for less motion (Windows' "Animation effects" off, macOS' "Reduce motion", GNOME's "Enable
animations" off; read at start and whenever the window is focused again), what shows that an agent works holds
still: a steady glow on its face, a still dot, and the window is drawn once a second for the time it has
worked. What opens or changes places is there at once then (`Ui::still`). Model requests, tools, the Claude Agent's process, calls and
file reads run on other threads and post results to the event loop; every file write goes through one
writer thread.

## Storage

Everything lives in `~/.atroxabot/`:

| Path | Holds |
|---|---|
| `config.json` | Providers (with their API keys), voice providers (with theirs), MCP servers, recent folders, the theme, window and zoom, what closing the window does, whether streamer mode is on, whether Claude accounts suggest the next message, whether the side panel is open, the order you dragged the agents and the sessions into, when unused worktrees are cleaned up, the repositories worktrees were made in, and what a session does when its account runs out, which notifications are shown and how (only what was changed from the defaults), whether the computer is kept awake while agents work, how many cores what they run leaves free, how many sessions a lead has at work at once, and how you speak instead of typing (the model and its folder, the language, the keys, your own words, who tidies what you said, whether calls hear with the model). |
| `agents/<id>.json` | One file per agent. |
| `memory/<id>/notes.md` | An agent's own notes, for every project. Removed with the agent. |
| `memory/<id>/projects/<folder>-<hash>.md` | The agent's notes on one project: the folder's name, and a hash of its path. Removed with the agent's last session in that folder, and with the agent. |
| `sessions/<id>.json` | A session: its folder (and worktree, if any), the provider, model and effort it keeps, for an API session the system prompt it began with, what its account's engine has counted for it by model, whether it is a fork (and, until its first message, where Claude Code is to copy the conversation up to), the provider, model and effort its last message went with, whether it is its agent's lead or which lead steers it (and what that said to it that still waits for its turn), and what was said and done in its latest turn (its replies as they arrived and the pictures its tools showed), with a count of the entries before those. |
| `sessions/<id>.log` | The session's earlier entries, a line of JSON each, as many as its `.json` counts. A session with only one turn has none. |
| `sessions/.index.json` | What the sidebar and an opening session need: titles, each session's provider, model and effort, and the folder it was given (which says whose project notes go with it). |
| `usage.jsonl` | What every reply used (when, which agent and session, the provider its turn ran on with its name and mark then, the model, its tokens, cost and tool calls), a line each; where the requests of a turn were counted by model, a line for each model. The statistics are counted from it; it is started once from the saved sessions and only added to after that. |
| `limits.json` | Each account's plan limits as last reported or checked, with the model a week of its own counts. |
| `models.json` | The models each account offered the last time it said so, with their names and efforts: what a session's model is called until its account answers. |
| `icons/` | Your own pictures of providers (see *Provider marks*). The app only reads it. |
| `speech/` | The speech models you downloaded, a file each (and `<name>.part` while one comes down), unless you chose another folder for them. The app touches only the files of the models it knows. |
| `speech.json` | What you dictated, for as long as the Dictation page says, to copy again. |
| `speech-pace.json` | How quick this computer was with the speech models that listened on it: one figure a model, from which a model's card says how long you wait. |
| `speech-quiet.json` | Only while a dictation has other programs' sound lowered (Windows): which, and how loud each was. Gone when they are back; found at start, they are put back first. |
| `attachments/` | Pictures you pasted into a message, one PNG each. |
| `library/` | The installed skills (`skills/<name>/`), laid out as a Claude Code plugin (`.claude-plugin/plugin.json`), and `library.json`: the repositories you look in and where each skill came from. A skill folder you put in `skills/` yourself works too. |
| `cache/antigravity/run-*/` | What each running Antigravity process unpacked, removed when it ends; leftovers are removed at the next start. |
| `cache/repositories/` | The last download of each repository looked at, read again on the next look. |
| `worktrees/<repository>-<session id>/` | The git worktree of each session that works in one. The app makes and removes them; agents' file tools may work in them as in any folder. |
| `desk/` | The empty folder an agent's lead is started in, as it has no project of its own. |
| `claude/<id>/` | The Claude Code configuration folder of each extra Claude account. Claude Code owns what is in it. Removing an account in Settings leaves the folder, and so its sign-in, where it is. |
| `codex/<id>/` | The Codex home of each extra Codex account. Codex owns what is in it. Removing an account in Settings leaves the folder, and so its sign-in, where it is. |
| `antigravity/<id>/` | The folder of each extra Antigravity account. Antigravity owns what is in it, but for the copies of your own `AGENTS.md` and `GEMINI.md` the app keeps there (`.atroxabot-rules.json` says which they are). Removing an account in Settings leaves the folder, and so its sign-in, where it is. |
| `antigravity.json` | What each Antigravity account offered when it was last asked (its models, their levels, its commands), so that starting the app starts no Antigravity. Nothing of a sign-in is in it. |
| `grok/<id>/` | The Grok home (`GROK_HOME`) of each extra Grok Build account. Grok owns what is in it. Removing an account in Settings leaves the folder, and so its sign-in, where it is. |
| `grok.json` | The levels each Grok Build account's models think at, as its sessions said them, and the model and level last in use. Nothing of a sign-in is in it. |
| `desktop.log`, `desktop-crash.log`, `desktop.lock` | The app's log (every time an agent's process ended unexpectedly is in it, with the last thing it said about why), crash reports, and what keeps it to one running copy. |

Files the app writes are written atomically, `0600` on Unix. An API key is only sent to the address it was
saved for.

A session is not written again whole each time it is saved: a long one would be tens of megabytes, after
every turn. Its `.json` is replaced atomically and holds the turn that still changes; the turns before it
are added to its `.log`, which is otherwise left alone (cut back only where an earlier entry changed after
all: a task in the background that answered late, `/clear`). Whatever the log holds beyond the lines the
`.json` counts is not read, so a crash in the middle of a save leaves the session as it was before the save
or as it is after it. A session saved this way says so (its `version` is 2): an AtroxaBot from before the
log lists it and leaves it closed, where it would otherwise read the last turn alone and save over the rest.
A session from before is read as it always was, and saved this way from then on. `core/src/session.rs`
says how a save decides what to write.

## Releases

The version lives in one place: `version` under `[workspace.package]` in `Cargo.toml`. The settings show
it, the Windows executable carries it (its file properties and the Task Manager say "AtroxaBot" and the
version), the installer writes it into Windows' list of installed apps, and a release's tag is `v` and it.

```sh
sh packaging/release.sh 1.2.3     # sets the version, commits that, tags the commit v1.2.3
git push origin HEAD v1.2.3       # publishes
```

Pushing the tag starts the release pipeline (`.github/workflows/ci.yml`). It refuses a tag that is not the
version in `Cargo.toml`, builds every platform, signs the release, checks it with the app's own code, and
publishes it on GitHub all at once:

| File | For |
|---|---|
| `AtroxaBot-Setup-x86_64.exe` | Windows: the installer (Inno Setup, `packaging/windows/atroxabot.iss`). |
| `atroxabot-windows-x86_64.zip` | Windows, without installing: the executable and the licenses. |
| `atroxabot-windows-x86_64.exe` | What the app on Windows updates itself from. |
| `atroxabot-macos-arm64.tar.gz` | macOS on Apple silicon: `AtroxaBot.app`. Also what the app there updates itself from. |
| `atroxabot-linux-x86_64.tar.gz` | Linux: the binary and `install.sh`. Also what the app there updates itself from. |
| `update.manifest` | What the release is, signed: the version, and the size and SHA-256 of the three files the app updates itself from. |

How the app takes an update (`crates/core/src/update.rs`, whose module comment is the rule book):

- It asks GitHub for the newest release's `update.manifest`, and only when you click *Check for updates*.
  *Update* downloads it; a downloaded version waits until you click *Restart to update*.
- The manifest must be signed with the release key (Ed25519). The key's public half is
  `packaging/update-key.pub`, compiled into the app. Its private half is the repository's Actions secret
  `UPDATE_SIGNING_KEY` and is never in the repository. Keep a copy of it somewhere safe: without it no
  installed copy can be updated any more (each would have to be installed again by hand, with a new key),
  and whoever has it and can publish a release here can update every installed copy.
- The version in the manifest must be newer than the one that runs.
- The download must have the size and the SHA-256 the manifest gives it, before it is unpacked or put in
  place.
- Putting it in place moves what the app runs from aside (the executable on Windows and Linux, the whole
  `AtroxaBot.app` on macOS) and the new version in; if that fails the old one is moved back. The new
  version starts, waits for the old one to close, and clears away what was left beside it
  (`atroxabot.exe.old`). On Windows it also writes its version into the installer's entry among the
  installed apps.

So the app must be able to write to the folder it runs from. The installer's folder
(`%LOCALAPPDATA%\Programs\AtroxaBot`) is one; where it cannot, the settings say so and offer the download
page.

To build the installer on your own computer: install [Inno Setup 6](https://jrsoftware.org/isinfo.php),
`cargo build --release -p atroxabot`, copy the license texts into `licenses/` as the pipeline does, and
`iscc /DVersion=1.2.3 packaging\windows\atroxabot.iss`.
