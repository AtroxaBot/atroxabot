# Known limits

Deliberate, for now.

- **Codex accounts**: not everything was run against a signed-in account yet (see
  [Codex accounts](ACCOUNTS.md#codex-accounts)). `/compact` is not sent to Codex (it summarises by itself), the context's breakdown and a reply's cost
  are not known for it, and its sign-in status is read when the app starts and when you come back to the
  settings.
- **Antigravity accounts**: no whole session was run against the real binary yet; Google's terms permit an app
  like this one since December 2026 (see [Antigravity accounts](ACCOUNTS.md#antigravity-accounts)). Its plan limits
  are as old as the last time you looked: its replies do not report them. Who is signed in, a reply's cost and the context's breakdown are not known for it; its sub-agents show as
  one call with what they returned; the skill library is not given to it; it takes up to a minute to
  start; and a session a used-up quota stopped never goes on by itself. Whether it is signed in is read
  when you come back to the settings or choose *Check again* behind the account's dots, and for your first account
  that check does not ask Antigravity to use its sign-in: should it say "not signed in" although you
  are, send a message, which does. An error of the model's provider that Antigravity writes as its
  reply is shown as a reply, not as a failed turn.
- **Grok Build accounts**: not run against the real binary yet, and what xAI's terms allow an app like this
  one is not settled (see [Grok Build accounts](ACCOUNTS.md#grok-build-accounts)). Its plan limits, who is signed in,
  a reply's cost and the context's breakdown are not known for it; its sub-agents and what it runs in the
  background show only as far as the protocol's own updates say; the skill library is not given to it; it
  wears no logo; and a session a used-up limit stopped never goes on by itself. How much it may do is set
  as its process starts: a session's process is started anew when its agent changes.
- **Worktrees**: merged work is recognised from what your repository knows, so a pull request merged on
  the server counts once you have fetched or pulled (the app does not fetch); until then the
  unused-worktree rule cleans it up. What git ignores in a worktree (build output, a local `.env`) goes
  with it; what `.worktreeinclude` names is copied in again when the worktree is made again, anything else
  is not. Nothing is installed in a new worktree by the app: the agent does that. A session that has started cannot move into or out of a worktree; start a new one.
- **Agents**: no scheduled jobs, and no handoff from one agent to another: a [lead](FEATURES.md#the-lead) works with
  the sessions of its own agent.
- **The lead**: an agent has one. What it asked you for (sessions to start, one of yours) and the news it was
  not told yet live as long as the app does: after a restart it is told that the app was started again, and
  looks for itself. A session that waited for its turn waits on until another of the lead's is done, or you click *Start now*. It does not
  see what a session's subagents said, only that they ran. Its sessions' branches are not merged by
  themselves: ask it to. The files it is told a turn edited are those its edit tools changed (its
  subagents' too), not what a command it ran wrote: for that it reads the diff. That Codex takes and calls its tools was checked for real, a whole conversation of a lead on Codex
  was not.
- **DeepSeek**: built from its documentation and not yet run against the real API. Its peak hours skip
  Chinese public holidays, which the app does not know: in those hours of such a day a reply is counted
  at twice its cost. Of its two web searches the agent has the one made for agents (its Search API, a
  tool the app runs); the web tools that run on DeepSeek's side (`deepseek_web_search`,
  `deepseek_read_url`) are for a chat without other tools and are not used, and neither are its Fetch API
  (the app's own `fetch` reads a page) and searching by picture. A search the turn was stopped right
  after is not counted in the session's cost. Its coding tool (`dsh`) is no account type here: DeepSeek
  is an API provider, with a key. Other OpenAI-compatible providers (OpenAI, OpenRouter, Ollama) have no
  web search here: their agents only `fetch`.
- **API agents**: their subagents share their agent's model and cannot ask you anything, keep a task list
  or start subagents of their own; what they use is in the statistics but not in their session's total,
  and neither is what a summary of the conversation used. A subagent's reply that broke off after it
  showed something is not asked for again: its call fails, and the agent decides. What a subagent
  thought before a reply that said nothing stays in its card when that reply is asked for again.
  Of an API agent's other calls in one reply, only those that look (`read`, `list`, `search`) run side by
  side. MCP servers behind OAuth are not supported for API agents: static headers only. Anthropic does not
  document clearing old tool results beside its compaction: should it refuse the two together, the app
  stops asking for the clearing until it is started again.
- **`search`** reads the usual regular expressions (classes, groups, `|`, repetition, `\b`) but no
  look-around or back-references: such a pattern is looked for as plain text, and the answer says so. It
  matches within a line.
- **Selection** does not reach into reasoning or a tool's details (finding with Ctrl+F does). Find looks
  through what the conversation shows, so not through reasoning or details that are folded away, and not
  through a subagent's conversation unless that is the one open.
- **Edits as a diff** show what the agent's own edit calls say: a file a command changed (a formatter, a
  script) is not in a turn's list, and the lines of an edit are compared within what the call quoted, not
  with the file on disk.
- **Pictures**: a reply shows only PNG, JPEG and WebP files on this computer, not GIFs or pictures online;
  a picture in a heading or a table stays text. A JPEG turned by its EXIF data is laid out at its size
  before turning. An opened picture of more than 24 million
  pixels, or longer than 8192 a side, is zoomed from a copy of that size; a GIF is not decoded, so one you send
  shows as a placeholder.
- **Git**: the side panel shows the repository and switches branches; it does not commit, push, pull or
  create a branch (ask the agent). A diff's long lines scroll sideways (a sideways wheel, or Shift and the
  wheel) by columns of one width, so a long line of wide characters drifts. It shows the repository of the
  session's folder only: work the agent does in another one is seen from a session there. Of the commits that wait to
  be pushed, and of those of the last 24 hours, the newest 50 are read; more that wait are only counted. A commit opens as one diff of all its files
  (a merge against its first parent), cut after the first 200 KB. The commits to pull are counted, not
  listed.
- **Statistics** count by UTC day, and a reply saved before replies were dated counts on the day its
  session was last changed. What a session used before the usage log existed is only counted if the
  session was still there when the log was started; for those replies the provider is only known for
  Claude accounts.
- **Files** that are not pictures go to the agent by path: an API agent asks before reading one outside
  its folder. A picture is read from where it is each time it is sent, so one moved or deleted later is
  only named. Pasting copied files works on Windows; elsewhere only a copied picture. A file named with
  `@` is read into the message by Claude Code on a Claude account; an API agent gets its path and reads it
  with its own tools.
- **Skills**: a marketplace's plugins that come from npm, an archive or a command are not offered (only
  their GitHub and Git sources are), and only a plugin's skills are taken, not its commands, agents, hooks
  or MCP servers. A repository's `.json` address alone cannot be read; add the repository it is in.
  Repositories are not looked at by themselves: those your skills came from are read once when the Skills
  page first opens, to find updates.
- **Per provider**: questions, subagents, the task list and `/compact` are Claude accounts' and API
  agents' (Codex, Antigravity and Grok Build have their own), and the plan's limits are Claude, Codex and
  Antigravity accounts' (skills work on every provider but Antigravity and Grok Build).
- **Messages while it works** are read after the tool calls in progress: one long call (a test run, a
  subagent) keeps a message waiting until it is done, unless you use *Send now*, which stops that call. A
  Claude Code older than about 2.1.219 cannot drop a message it was handed when you press Stop: it answers
  it after all. A turn's file changes cannot be undone (rewound) yet. A subagent's words show when Claude
  Code sends them: piece by piece if it streams them, but Claude Code 2.1.322 sent none of a subagent's
  text before its result when this was checked.
- **Calls**: no echo cancellation; one text-to-speech request at a time; the speech filter's two spoken
  phrases ("I've put the code on screen", "a link") are English.
- **Text**: no complex-script shaping (Arabic joining, Indic reordering) and no bidi.
- **Secrets on screen**: an API key shows as stars while it is typed and is never shown again once saved
  (so does an answer Codex asks for as a secret);
  the headers and variables of an MCP server are shown as typed.
- **An agent's picture** is used from where it is on disk; move the file and the drawn face comes back.
- **Diagrams** are drawn from Mermaid's syntax, not by Mermaid: what a kind's reader does not know is
  left out and said, and a layout differs from Mermaid's. Sankey, block, packet, C4, requirement,
  architecture, kanban and ZenUML diagrams are not drawn and stay code blocks. Words in a diagram cannot
  be selected and are not found by Ctrl+F (*Copy* gives the text); Markdown and icons inside labels show
  as plain words; an upright axis name stands level, since words are not turned; front-matter
  configuration and themes are not read, since a diagram wears the app's theme. A Gantt chart has no
  compact mode and draws no lines between tasks that wait on each other; the newest flowchart shapes
  and kinds of participant are drawn as the nearest shape there is, or a box; a git graph's main branch
  is always `main`, whatever its configuration names it; a pie's slices go by size, not in the order
  written. The values at a chart's bars are left out where a line would run through them. What is read is capped (256 KB, 4000 lines, 400
  characters a label, some hundreds of nodes and lines by kind), and in a diagram far larger than one
  reads, very long lines run straight and dashed lines are drawn whole, so that none of it can stall
  the app.
- **Notifications**: on macOS they are Script Editor's (they are sent through `osascript`), and neither
  there nor on Linux does a click on one open its session; both are written and unit-tested, and have
  not been run. Windows' are tested up to Windows taking them: how they look in the notification centre
  of each Windows version is not. Linux has no tray icon (that needs a D-Bus client), so there the
  window still minimises.
- **Keeping the computer awake** is tested on Windows. On macOS and Linux it is written and has not been
  run; a Linux desktop that is neither GNOME nor one that listens to systemd's idle inhibitors may go to
  sleep all the same.
- **Keeping cores free** is for Windows and Linux: macOS does not let a program say which cores another runs
  on, so the setting is not shown there. Neither is it on a Windows computer with more than 64 threads. On Linux its
  tests were run, not the app itself, and what an agent started that lost its parent (a server left in the
  background, say) keeps the cores it had when you change the number. A program an agent uses but did not start, such as
  Docker or a build server that ran already, is not held to it. Memory is not limited: a program that is refused
  memory mostly crashes instead of making do.
- **Pull request cards** read `gh` and the GitHub MCP server only: a pull request made another way (a
  `curl` to the API, another host's own tool) shows as the plain call it was. A card says what the
  conversation did, not how the pull request stands now: that is the side panel's. A command is read as
  text, not run: what a script or a shell function did inside is not seen, and a merge the command line
  skipped (`false && gh pr merge 5; true`) is believed when nothing it printed says otherwise. On GitHub
  Enterprise Server (a company's own host) a card shows what the call said and is not completed from `gh`.
- **Forks** of a Codex, Antigravity or Grok Build session start from what was said, not from the
  engine's own record: their reasoning is not carried over. So does a fork of a Claude session from a
  message it sent under another account than it uses now, and a fork made inside the part a fork took
  over from its session: Claude Code's record of those is another conversation's. A fork of a session in
  a worktree works in that worktree's folder until its first message makes its own: remove that worktree
  in between and the fork starts from the repository instead.
- **Speaking instead of typing** was run on Windows only. The macOS and Linux parts (the keys, the paste,
  the bar) are written, and compiled, linted and unit-tested in CI, and have not been tried on a real desktop.
  On macOS, typing into another program wants the app allowed under Privacy & Security, Accessibility;
  until then the words are copied. A program that runs as administrator on Windows is not typed into (the
  words are copied). The space before dictated words, and whether they begin with a capital, comes from asking
  the program what stands before the cursor. Tried: the plain and rich text fields of Windows, and the fields of web pages in Edge.
  Not tried: Chrome, VS Code and the other programs built like a browser, Word, and anything on macOS.
  A terminal is not asked, Linux has no asking, and a program that runs as administrator does not
  answer; there the words go in as they were heard. Where a sentence goes on, a name the app cannot know
  loses the capital the model gave it: add it to your names and words. A line break is said in seven
  languages only, and a terminal inside another program (an editor's) or under Wayland is not known to be
  one: a line break said there is typed. That a program read the
  words before the old clipboard is put back is known on Windows only, and was measured with text fields
  told to paste, not with the keys in Chrome, Word or a terminal; macOS and Linux wait half a second.
  There is no
  echo cancellation: what the speakers play is heard too. Other programs' sound is lowered or paused on
  Windows only, and only what plays as you begin to speak: what starts meanwhile stays as loud as it is,
  and a call in another program is lowered like anything else (choose *As they are* for that). What
  is paused is what the system's media controls hold; whether a program did pause is not waited for. Another
  program that listens to the same keys writes what was said as well: the app only says so, and only on
  Windows. After a graphics driver was updated, the first dictation may wait for it once. A name of your
  own in several parts (`speech-pace.json`, "Claude Code") is finished by a Parakeet model one part at a
  time, so the model itself puts right less of it than of a single word; what it leaves is put right
  afterwards where the letters are close. A sign of your own stands against its word by what it is ("/"
  against what follows), which is not what every use of it wants.
- **Releases** are not code-signed: Windows warns when the installer is first run (*More info*, *Run
  anyway*), and macOS when the app is first opened. Only Windows has an installer. The app's own update is
  tested on Windows up to the swap (the checks, the download, putting it in place); on macOS and Linux it
  is written and unit-tested, and has not been run against a real release.
