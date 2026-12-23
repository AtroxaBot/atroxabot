# CLAUDE.md

AtroxaBot is a native desktop app for agents the user chats with and calls. It is a Cargo workspace:
`crates/cli` (what the transports of the installed CLIs share: starting a binary, its pipes and its end),
`crates/claude-agent` (the Rust port of the Claude Agent SDK's transport), `crates/codex` (the transport
for the installed Codex CLI's app server), `crates/acp` (the Agent Client Protocol, in the dialect of each
agent that speaks it), `crates/antigravity` (the installed Antigravity CLI's `agy acp`, on `crates/acp`),
`crates/grok` (the installed Grok Build CLI's `grok agent stdio`, on `crates/acp`), `crates/mcp` (a small MCP client), `crates/diagram` (diagrams from Mermaid's text: one module per kind, laid out
into a `Scene`; std only, no GUI), `crates/core` (agents, sessions, API client, agent loop and tools, usage statistics, git, the sessions' worktrees, updating the app; no GUI), `crates/voice` (hearing on
this computer with the speech engine, dictation, Fish Audio and ElevenLabs, the call loop, audio devices) and `crates/desktop` (the app; package and binary
`atroxabot`). `README.md` is the front page: what the app is, how to get it and what it does, in a few lines
each. Keep it short: a new feature is a line there at most. The reference is in `docs/`: `FEATURES.md` describes
every feature, `ACCOUNTS.md` how each account's tool is run and what its maker's terms allow, `DEVELOPING.md` the
build, the crate layout, the storage format and releases, and `LIMITS.md` what is not done. Read them before
changing behaviour, and keep them current when you do.

```sh
cargo run --release -p atroxabot
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

## Hard requirements

- **Anthropic's terms, for Claude accounts.** Run the user's installed Claude Code binary as published:
  never bundle, modify or wrap it, and never pass `--bare`. Never read, store, set, strip or forward its
  credentials (no credentials files, no `ANTHROPIC_API_KEY`, no OAuth tokens), and never add a Claude
  sign-in to the app: signing in is `claude auth login`, started in a terminal the user sees, and installing
  is Anthropic's own installer (`CLAUDE_INSTALL`), started the same way, and updating is its own
  `claude update`, the same way again: the app never downloads or places the binary itself. The app
  sets `CLAUDE_CONFIG_DIR` to select an extra account's configuration folder, which is how Anthropic
  documents using several accounts (the app never looks inside that folder), and, as the official Agent
  SDK does, `CLAUDE_CODE_SDK_READS_SESSION_STATE`. Whatever else the official SDK does is fine to do when
  it serves the app better than our own way; but do not set `CLAUDE_CODE_ENTRYPOINT` or
  `CLAUDE_AGENT_SDK_VERSION`, which would say the app is Anthropic's SDK. The UI says "Claude", never "Claude Code" as a
  product name of ours (a plain statement that it runs the user's Claude Code is fine). `docs/ACCOUNTS.md`'s
  section on this is the reference; re-read Anthropic's pages linked there before changing how the binary
  is started.
- **Codex accounts, the same way.** Run the user's installed Codex binary as published (`codex
  app-server`), never a `.cmd` shim. Never read, store or forward its credentials, never send
  `account/login/start`, and refuse its requests for tokens: signing in is `codex login`, started in a
  terminal the user sees, installing is OpenAI's own installer (`CODEX_INSTALL`) and updating its own
  `codex update`, the same way. The app
  sets `CODEX_HOME` to select an extra account's folder and never looks
  inside it. What the app gives Codex (MCP servers, the skill library, a Windows sandbox where the account
  names none) is for the run only: nothing is written to an account's configuration. Who answers an approval
  is always said (`Reviewer`: Codex's own review only at *Auto*), and what "always allow" covers
  (`command_kind`) is never wider than the button says.
- **Antigravity accounts, by Google's terms**, which are not Anthropic's: `docs/ACCOUNTS.md`'s "What Google's
  terms allow" is the reference, with the pages it was read from. Read them again before changing how
  the binary is started, how it signs in, or what a session does by itself, and never take a rule over
  from Claude or Codex without checking it there. Run the user's installed Antigravity binary as
  published (`agy acp`), never a `.cmd` launcher, and say the app is AtroxaBot, never another client.
  **A person drives every session**: nothing sends Antigravity a message by itself and no account is
  changed by itself (`Shell::hands_on`: a session a quota stopped stops there, whatever the settings
  say), and Antigravity is never made the engine of another agent or of anything that runs unattended.
  **The sign-in never leaves the binary**: never read, copy, store or forward its tokens, and never call
  Google with them. Its plan limits are asked of its own `/usage` over `agy acp` (`antigravity_usage`), only when
  the user looks (`Shell::show_limits`), never on a timer and never with `agy usage`, which would need an added
  account's sign-in copied; and only of a binary that offers the command, as to another it is a message. Asking the binary to use the sign-in it has is fine
  (`authenticate` with `oauth-personal`): a session does when it is told it needs one, and the
  settings' check does only for an added account, never where it could open a browser the user did not
  ask for. Signing in is `agy acp --login`, started in a terminal the user sees, and installing is
  Google's own installer (`ANTIGRAVITY_INSTALL`), and updating its own `agy update`, the same way. The app
  gives an extra account a folder
  of its own (`--gemini-dir`, with `SSH_CONNECTION` so that Antigravity keeps the sign-in there); in an
  account's folder it only puts copies of the user's global `AGENTS.md` and `GEMINI.md`, with a note of
  which files are its copies (`share_rules`, `.atroxabot-rules.json`), and removes the empty conversation its own check left (`forget_conversation`). It unpacks itself at
  every start: never start it only to ask what an account offers when that is kept already
  (`antigravity_info`, `antigravity.json`): only the user's refresh, or their update of it, asks anew.
- **Grok Build accounts, by xAI's terms**, which are not settled: `docs/ACCOUNTS.md`'s "What xAI's terms allow" is
  the reference, with the pages it was read from; read them again before changing how the binary is
  started, how it signs in, or what a session does by itself. Run the user's installed Grok binary as
  published (`grok agent stdio`), never a `.cmd` launcher, and say the app is AtroxaBot. Until xAI says
  otherwise it is held to Antigravity's rule: **a person drives every session** (`ConnectionKind::is_hands_on`)
  and Grok is never the engine of anything that runs unattended. **The sign-in never leaves the binary**:
  never read `auth.json` or call xAI with its tokens (so no plan limits), and ask it only to use the sign-in
  it keeps (`authenticate` with `cached_token` and `_meta.headless`), never to open a browser. Signing in is
  `grok login`, installing xAI's own installer (`GROK_INSTALL`) and updating `grok update`, each in a
  terminal the user sees. An extra account is a `GROK_HOME` of its own, which the app never looks inside.
  How much Grok may do is said on its command line (`--permission-mode`, `--always-approve`), and it is
  never answered with a grant that outlives the session (only `allow-edits-session`).
- **Rust-native, custom UI.** `winit` + `wgpu`, and we draw the app's interface ourselves. No UI
  frameworks (egui, iced, Tauri, …).
- **Beautiful, elegant and fast.** Redraw only when something changes, do minimal work per frame, and keep
  the single-pipeline, single-draw-call renderer (`gpu.rs` + `shader.wgsl`). New visual effects go into
  that pipeline as new quad kinds, never as extra passes. **A frame costs what is on screen, never what the
  session holds**: nothing reads, parses, sums or copies a whole session per frame or per event. Of a
  conversation only the entries in view are worked on (`Thread::draw_main`, `Seen`); what a row shows is
  read from its tool call once (`Thread::row`); what is summed up from a session is worked out when it
  changes (`Thread::todos`, `Thread::total`). A copy of a session copies pointers (`Entry::Reply` is an
  `Arc`: change a reply through `Arc::make_mut`, and only the one that changes), and a save adds the turn to
  the session's files (`core/src/session.rs`, whose module comment is the rule book). A shadow under
  something opaque is `Painter::shadow_under`. A frame that came out like the last is not presented
  (`Frame::Same`), so whatever makes the window lose what it shows calls `Renderer::forget`. Measure, don't
  guess: `cargo test --release -p atroxabot costs -- --ignored --nocapture --test-threads=1` (`shell/perf.rs`)
  says what a frame costs; run it before and after touching what is drawn every frame.
- **Cross-platform:** Windows, macOS and Linux.
- **Dependencies are costly.** Add one only if it is truly required and can't reasonably be written by
  hand, with a `# why:` comment. No `thiserror` (write error types by hand: `Display` +
  `std::error::Error`), no `anyhow`, no async runtimes (threads and blocking I/O), no convenience crates.
- **Code quality:** every public item has doc comments, `clippy::pedantic` stays clean, no `unwrap`s on
  fallible runtime paths, non-trivial logic gets a small unit test. Parsers survive hostile input.
- **Token discipline:** within a session the system prompt and tool list do not change and history is only
  appended to (this keeps the prompt cache and Claude's thinking blocks valid). That goes for an account's
  process too: it is started again under the prompt the session began with (`Session::account_prompt`),
  takes another model or effort as it runs (`ClaudeAgent::retune`), and is kept a while after the user
  looks elsewhere (`shell/warm.rs`) rather than closed and resumed. Never edit or reorder
  earlier turns of a request; add a note to the newest user message instead (see `CALL_STARTED`).
- **Secrets:** never log an API key. Config files are written atomically, `0600` on Unix. A key is only
  sent to the address it was saved for. Agents' file tools never reach `~/.atroxabot` (`tools::risk`),
  except to read the installed skills (`library/skills/`), to work in the sessions' worktrees
  (`worktrees/`) and in the leads' empty `desk/`.
- **Worktrees clean up after themselves** (`core/src/worktree.rs`, whose module comment is the rule book).
  Never leave one behind: whatever makes a worktree records it on its session, whatever removes a session
  removes its worktree, and nothing is removed while a `worktree::Lease` is held or while it has
  uncommitted changes the user was not told of. A new way to make or drop a worktree gets a test against
  real git there.
- **What runs for an agent is started in one place** (`atroxabot_cli::spawn`), so that the cores the user keeps
  free are free of all of it (`desktop/src/cores.rs`, whose module comment is the rule book; off until chosen). The
  app, the speech engine and what is opened for the user are never held to it.
- **Notes go with what they belong to** (`core/src/notes.rs`, whose module comment is the rule book). An
  agent keeps its own notes and one file per project (the folder a session was given). A session is told
  of its own project's only, at most 12 KB of notes ride along, and nothing is removed by itself: an
  agent's notes go with the agent, a project's with the agent's last session in that folder
  (`Shell::alone_in_project`, from `SessionSummary::folder`), and the armed delete button says so.
- **An agent's lead** (`core/src/lead.rs` and `shell/lead.rs`, whose module comments are the rule book) is the
  one session that reaches others, and only its own agent's. It has no folder, and nothing asks for one or shows
  git for it: it starts in the empty `lead::desk`, reads where its sessions work (`Session::reach`) and names a folder
  for each session it starts; one the user never worked in is always theirs to approve (`Place::New`). It reads
  all of them; it steers one it started or the user gave it, and the moment the user writes in one or releases it,
  that one is theirs (`Led::held`). It settles one request at
  a time and never for good; what an MCP server asks and any page to open is the user's
  (`lead::only_the_users`), and no request ever waits for a lead that is not going to answer it
  (`Shell::leave_unsettled`). It is woken by news, never polls, stays stopped once the user stopped it, and never
  runs on or writes to a hands-on provider. What it or the app writes is never passed off as the user's
  (`Sender`: a new way to send a message says who it is from). It names a provider, model and effort for a session
  (`lead_models.rs`): a name that fits none or several is answered with what there is, never guessed at, and a provider
  paid by use where its own is not is always the user's yes. Two sessions in one folder are never forbidden: the app
  gives it the facts (`lead_apart.rs`: who else is at work there, which files a turn edited and who else edited them),
  and every answer names the session by title and folder. Its tools and prompt are part of what a provider
  caches: every lead has the same, in the same order, held to a size by a test. Its page shows a session one way everywhere
  (`lead_page.rs`'s `session_row`: the provider's mark, title, what it does, model, folder, state), once per
  conversation on the board, and what it does with one as a line: never a card or a row more for the same thing.
- **Speaking instead of typing is off until asked** (`core/src/speech/`, whose module comments are the rule
  book; `docs/VOICE.md` says how it is put together). Before the user chose a speech model nothing of it is
  downloaded, loaded or listening: no thread, no process, no hook; from then on other programs' keys are
  watched for the keys the Dictation page shows (Ctrl+Space until the user chooses others), and not at all once
  they chose none, and the model is loaded by itself once only: as a program starts that never had it
  ready (`Shell::get_ready`), so that the graphics driver's work is not under the first words. A model is taken only with the catalog's size and SHA-256 (`speech/store.rs`), and
  is a row of `SPEECH_MODELS`: which stand in front for a language comes from its numbers. The engine runs
  in a process of its own (the app started with `--hear`, `voice/src/hear`), never in the app's. Sound never
  leaves the computer; words do only to the provider the user chose to tidy them (`speech/tidy.rs`: never a
  hands-on account, and never in the way of the words). **A person sends every message**: what is dictated
  lands in the message box or where the user types, and nothing sends it. Of what the user presses in other
  programs (`elsewhere/`) nothing is kept or looked at beyond whether it is their keys, and of what another
  program presses only whether it wrote while the user dictated, which is said once and never taken away
  (`Pressed::Written`); of what another program holds only the few characters before the cursor are asked,
  as words are put there, to know whether a space is missing and whether a sentence goes on (`elsewhere::before`: never of a field typed
  blind or a terminal, and they are not kept), and a line break that was said is never put into a terminal, where it would run what stands there (`Before::Prompt`); what a platform cannot do it says (`Elsewhere::trouble`, `Pasted::Copied`). With the app in front the keys are the
  microphone of whatever text box is typed in (`shell/place.rs`: a new box needs a `Place`, and one that holds a
  key or a secret is `Typing::Hidden` and takes none), which shows what it hears itself (`heard.rs`) and is never
  pasted into, and the app's own window hears them too (`Shell::own_speech_key`). A dictation
  goes on while the user looks elsewhere (`SpeechView::away`: the bar shows it, and the words land where they were
  begun). It can be left at any moment until its words are there (Esc: `Shell::dictating_elsewhere`), and no press is
  dropped without a word. What other programs play is lowered or paused only while the microphone listens to
  a dictation, and is as it was whatever ends it (`elsewhere/quiet.rs`: what is lowered is written down first,
  `speech::Lowered`, and a volume somebody else moved is theirs). The bar over other programs is drawn by the
  app's own painter (`pill.rs`, `Renderer::draw_aside`), never by a second renderer.
- **Updates only when asked** (`core/src/update.rs`, whose module comment is the rule book). The app never
  looks for a release by itself: not at start, not on a timer, not in the background. Looking, downloading
  and restarting are each the user's click in Settings, General. A release is taken only when its manifest
  is signed with the key in `packaging/update-key.pub`, is newer than what runs, and the download has the
  manifest's size and SHA-256: never weaken or skip one of these, and never put the key's private half in
  the repository. The version lives only in `Cargo.toml`'s `[workspace.package]` (`packaging/release.sh`
  changes it and tags it); the release pipeline, the installer and the app all read it from there.
- **Safety:** links from replies only open `http(s)` and `mailto` in the browser, and files on this
  computer through `platform::open_file`: a file opens only when its kind only shows
  (`platform::opens_itself`), anything else is shown in its folder; a reply never starts a program. A tool call that changes something,
  runs a command or goes online is asked about unless the agent's autonomy allows it.
- **Testing:** the owner tests the GUI. Don't drive the app with computer use; `cargo build`, `clippy`
  and `test` are enough. To look at a visual change, render the screens offscreen:
  `ATROXABOT_SNAPSHOTS=<folder> cargo test -p atroxabot snapshots -- --ignored` saves each scene in
  `shell/snapshot.rs` as a PNG per theme (add a scene there for a new surface). Tests that use real
  services are `#[ignore]`d and spend the owner's usage: run one only when a change needs it. CI spends
  the owner's minutes too: it runs for main and for a tag, never for a push to a branch. Check here first,
  and ask it for a branch (`gh workflow run ci.yml --ref <branch> -f os=<system>`) only when code for a
  system this computer cannot build changed, once, for that system.

## Design

Modern, quiet and uncluttered. The colour on screen is an agent's own (`theme::agent_color`): on its face
(`orb.rs`), faintly washed down the top of its canvas and behind the message box while it works, and as the accent
(`Palette::in_color`, blended in `Shell::wear_colour`) of what is there to press, what needs the user, the open
session and the user's bubbles, unless the user chose the theme's own (`Config::plain_accent`). What opens over the
app (a modal, and a list it opens) is the app's and not the agent's: it always wears the theme's own accent. Everything else is the
theme's greys, and **no outline ever wears a colour**. `an_accent_in_any_agents_colour_reads_on_every_theme`
holds every colour an agent may have to its contrast: change a palette only with it green.
The exceptions are what a diff adds and removes (`Palette::positive`, `Palette::danger`), the parts
of a diagram (`Palette::chart`), how a pull
request stands (open green, merged `Palette::merged`, closed red: `panel::pull_mark`), in the side panel
for the branch's and on the card of one the conversation opened, merged or closed, and a provider's
mark: its platform's logo (`logo.rs`, drawn from an outline through the glyph atlas with `Painter::logo`,
in `theme::provider_color` where the platform has a colour; or, for a mark one colour cannot say, its
owner's own picture, `logo::Picture`, drawn with `Painter::mark`), or a picture the user put in
`~/.atroxabot/icons/`. The owner decided the logos are fine to show as nominative use: they only say
which platform a provider is. Never use one as the app's own branding.

- The shell: the app draws its own title bar (`titlebar.rs`). The sidebar sits on the window
  (`Palette::panel`) with the open agent and its sessions on a sheet (`Painter::sheet`, `Palette::sheet`); the
  session floats beside it on a rounded canvas (`Palette::bg`), and each part of the side
  panel lies on such a sheet of its own (`panel.rs`'s `Boxes`). A sheet has no outline; only what floats (the
  message box, a card over it, a menu) has an edge, lit from above (`Painter::raised`). **Never a box in a box**:
  inside a card or a sheet things are told apart by room and a separator line. The side panel (`shell/panel.rs`: usage, tasks, subagents, plan limits, what an API provider's account has left
  where it tells (`shell/balance.rs`), and git, which it shows but does not
  commit or push: that is the agent's) shows what it has. Of git it never says less than there is
  (`core/src/git/standing.rs`, whose module comment is the rule book): a commit moves from *To push* to *Pushed* and
  does not vanish, one no remote has is listed whatever its branch tracks, and only the refresh button asks the
  remote. The agent editor, the settings, the statistics and
  a diff are modals (`widgets::modal`), the spotlight and an opened picture (`shell/picture.rs`) ones of
  their own shape; menus, the approval card and
  the composer float on `Palette::surface` with a soft shadow. The top bar holds only what belongs to
  the session; the sidebar holds the app's as icons: search and a new agent over the agents, settings
  and statistics at its foot. Under the message box: the paperclip at the left, the model at the right.
- The tools the accounts run (Claude Code, Codex, Antigravity, Grok Build) are known without an account (`shell/tools.rs`):
  in the settings' Providers page (`shell/providers.rs`) each is one sheet with all there is to it: its version and
  *Update* (or *Install* while it is missing), then its accounts, then what adds one. One not installed and without
  an account stands at the page's foot. Nothing is added to a tool that is not
  installed; adding an account is a choice between the one in the user's terminal and one kept apart. What else can
  be done with a provider is behind the dots of its row (`Menu::Provided`). Say
  what a provider is with rows and buttons: one short note under the accounts is all the page explains.
- The settings are laid out as the app is: the pages on the window's ground, the open one on a canvas. **What
  belongs to one thing is on one page**: the app (General, Appearance, Notifications), its agents (Providers,
  Sessions, Skills, Integrations), speaking (Dictation, Calls); what few users need stands at a page's foot or on a
  page that opens from it, never beside what everyone needs. Every page is made of `group.rs`'s rows on sheets and of nothing else: a new
  setting is a row (a name of a few words and at most one short line that says what the name does not), without an
  icon, a card or an explanation of its own. Adding to a list is its last row, and its form takes that row's place.
- Whether a session works in a worktree of its own is a switch in the folder menu of the top bar, the
  session's until its worktree is made; what is on disk is listed in the settings' Sessions page (`shell/worktrees.rs`).
- A ```` ```mermaid ```` block is drawn as a diagram once its closing fence was read (`Doc`'s `Deco::Diagram`,
  `diagram.rs`); it opens large as a modal (`shell/chart.rs`). A kind is a module of `crates/diagram` that reads
  leniently (`Source::problem` for a line it leaves out, never a panic, caps on everything it reads) and paints
  by `Role`, which the app maps to the theme: greys for what a diagram is built of, and the theme's eight
  colours (`Palette::chart`, measured: change one only with `chart_colours_are_seen` and the colour-blind
  distances kept) for the parts of a whole (`Role::Part`, its faint `Role::Soft`, a group's ground
  `Role::Tint`), in the order they are told, never cycled: a ninth is a grey. A kind never has a colour of its
  own, colour always says which part something is and is named beside it, and words stay in the text's inks.
  A colour the diagram's own text asks for is kept (`Paint::Rgb`, or faint as a ground: `Paint::Wash`). It
  is laid out and made ready once (`Picture::new`), never per frame, and drawn with the pipeline's line and
  convex quads (`Painter::line`, `Painter::convex`: opaque colours only). Look at a kind with the `gallery`
  test before calling it done, and give it samples (`crates/diagram/samples`), which the tests read. The kinds
  an agent is told of are one line of `HOW_YOU_WORK` (`core/src/agent.rs`): a test keeps them to what is
  drawn and another keeps the line short. Every session pays for it: add nothing an agent already knows.
- A tool call that changes a file shows as the lines of a diff (`shell/change.rs`), and a turn that
  changed files lists them under its last reply. Text is found in the conversation with a bar that floats
  at its top (`shell/find.rs`); what is marked or found is washed under the text by the document itself
  (`Doc::mark`, `Doc::mark_selection`), so it shows in a code block too.
- What a number of the side panel is made of shows when the mouse rests on it, as a card (`tip.rs`:
  `Tip::card` with a `Figure` and rows), built in the closure `Ui::tip` takes, so only when it shows. Its
  parts are told apart by how strong their grey is (`panel.rs`'s `SHADES`), never by colour. A figure is
  a bar or a ring, as everywhere in the app: no grids of cells. The skills a
  conversation holds are read from it (`core/src/skills/loaded.rs`, kept by `Thread::skills`).
- An account that ran out of usage is said in the conversation and in the tray over the message box,
  never as a notice over the session. Notices (`Shell::notify`) are for problems nothing else shows.
- What happens while the user looks elsewhere is the system's to tell (`notice.rs`): the shell says what
  happened (`Action::Notify`, only for the kinds the settings leave on, never for a turn the user stopped
  or a session that goes straight on), and the app decides whether the user needs telling
  (`When::tells`). A notice is made of the few words it is given, never of a session read for it. On
  Windows the tray icon shows it, so the icon is in the tray while the window is hidden **or** a notice
  may still be answered (`App::end_notice`); never take it out from under a hidden window.
- **Streamer mode** hides at one place: the text engine (`TextLayout::rich`, through `Fonts::hidden`) lays out
  what `veil.rs` finds as dots, so a new surface that shows text needs nothing. What is private by what it is
  and not by its shape (another session's name, a recent folder) is drawn with `widgets::veiled` until the
  mouse is on it, and what leaves the app for the system to show quotes nothing. Never change the text itself:
  copying and agents get the real one. A layout kept between frames is made again when the mode changes
  (`lay_out_again`, from `Shell::draw`). A new shape to hide gets a line it finds and one it leaves in the tests.
- What a tool call did to a pull request is a card in the conversation (`core/src/pull.rs`, read from the
  call once: `Thread::pull`), and what a card lacks is asked from `gh` once (`git::pull_named`, which
  takes a name only when it cannot be a flag). The text it reads is the agent's: it never panics on it
  and never shows a card for a call that failed or did nothing yet, nor one that cannot say which pull
  request it is (`PullEvent::tells`). A card is whole the frame it first shows: what the conversation
  said before is taken when the call is read, never a frame later.
- A fork (`Session::fork_at`, `Shell::fork`) is a session of the same agent, never a view of another: it
  shares the replies (`Arc`), has files of its own, and leaves the session it came from untouched.
- An agent has no model or effort in its editor: both are chosen under the message box. There is no
  "auto" effort; `Shell::effort_in_use` gives every model a level of its own.
- The provider, model and effort are the session's (`Session::provider`, read through
  `Shell::agent_in_use` and `Shell::agent_of`, never straight from `Agent::connection`): a session keeps
  what it was left with, the top bar's chip swaps the open session's only, and the agent's own (its
  editor's provider) is where its next sessions start.
- Nothing of a session is changed or saved while its messages are still being read (`Shell::loading`):
  it would be saved over them. What is sent meanwhile waits for them.
- What the agent needs from the user rides on a card over the message box: an approval (`draw_ask`) or a
  question (`shell/question.rs`: its words are laid out as a reply's, `Doc::inline_in`, so a file it names
  that is there is a link, and in the line for the user's own answer a digit is written, never a pick:
  `QuestionForm::writes`; that line wraps and grows, and is spoken to like the message box). What the user sends while the agent works waits in a tray just above the
  message box until the agent reads it at its next step (`shell/queue.rs`); it is never a separate list or
  window. A session an account's usage limit stopped says in that tray when it goes on by itself
  (`shell/limits.rs`); it only does while the user leaves it be, and never writes in the user's name. A subagent is a card in the conversation and a row in the side
  panel's list under the tasks; either opens it in the conversation's place (`shell/thread.rs`), never as
  tabs or a separate window.
- An agent's system prompt is its own (`Agent::system_prompt`, plus `CLAUDE_TOOLS` on a Claude account),
  not Claude Code's preset: keep it short, and add to it only what an agent here needs.
- Say it with a control, not a sentence: a dropdown for one of many (`widgets::dropdown` + `Menu`), option
  cards for one of a few that need explaining, a switch for on or off, an icon where one is understood.
  Adding something is a button, then a choice of what, then only the fields that choice needs.
- Whatever scrolls uses `widgets::Scroll`: the wheel moves a target that never leaves the content, and the
  view eases after it. Call its `update` before drawing what scrolls and its `bar` after: the bar thickens
  under the mouse and drags, and while it is held (`Ui::held`) nothing else is hovered or clicked. An open
  list stays where its button was as it opened, so what would move that button puts the list away first
  (`Shell::menu_goes_with_its_button`: the wheel turned beside it, a window of another size).
- Colours and sizes live in `theme.rs`, from the active `Palette` (`p.theme`), never hard-coded, so every
  theme (Black default, White, Amber, Deep Ocean) keeps working.
- Icons come from the Lucide font (`ui::icon`): add a glyph by its codepoint from `lucide-static`'s
  `font/lucide.css`; the icon test checks every one resolves.
- Back and forward (the mouse's side buttons, Alt with an arrow) go through the sessions looked at
  (`shell/history.rs`). The shell says where the user is every frame (`Shell::mark_place`), so a new way
  of opening a session needs nothing; a menu or a modal is never a place, back only puts it away.
- **What moves is on a spring** (`Ui::spring`, `glide`, `arrive`, `blend`: critically damped, a quarter of a
  second, never an overshoot), so it can be turned around midway, is quick at any refresh rate and stands still
  with `Ui::still`. What opens takes its room with it (one agent folds as the other opens); two lines never fade
  over each other; what the user holds is under the mouse in that very frame (`Ui::hold`) and glides on from there. A
  thing that comes to rest asks for no more frames. Look at it on its way (`shell/motion_scenes.rs`).
- A row of the sidebar is dragged from anywhere on it (`sidebar::Drag`): it is lifted over the others, which make
  room, Esc puts it back (`Shell::drop_drag`), and the order goes to the settings when it is let go. A session let go
  over another agent is that one's (`Shell::give_session`, `Session::give_to`): only when it is finished
  (`Shell::stays`), with nothing left of the first (its process, what the user allowed it), and the conversation,
  folder and provider as they were. No engine takes other instructions for a conversation it has: whose it is now, or
  what the user rewrote of its agent, goes with the next message (`Session::introduce`), never by changing what stands
  before it. Nothing folds while it is carried: no agent moves away under the mouse.
- Three tool calls or more with no words between them are a line (`shell/steps.rs`), over as many replies as they
  took; the step the agent is on stands under it, in one place. An entry that is folded away has no height and is
  passed over; `Steps::stance` is what an entry's height hangs on. Never fold what the user must see: a subagent, a
  pull request's card, why a reply failed.
- With nothing said yet the message box stands in the middle of the page (`START_UP`) and goes down to its place
  with the first message: what opens from it must go by where the box is, never by the window's foot.
- An agent's face animates only while it is busy or on a call, so an idle app draws nothing.
