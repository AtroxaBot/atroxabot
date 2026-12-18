<div align="center">

<img src="docs/icon.png" width="88" alt="">

# AtroxaBot

**A fast, native desktop app for AI agents you chat with, hand work to, and call.**

[![Latest release](https://img.shields.io/github/v/release/Atroxabot/atroxabot?style=flat-square&label=release&color=2b2b2f)](https://github.com/Atroxabot/atroxabot/releases/latest)
[![Windows, macOS, Linux](https://img.shields.io/badge/runs_on-Windows_%C2%B7_macOS_%C2%B7_Linux-2b2b2f?style=flat-square)](#install)
[![MIT or Apache-2.0](https://img.shields.io/badge/license-MIT_or_Apache--2.0-2b2b2f?style=flat-square)](#license)

[**Download**](https://github.com/Atroxabot/atroxabot/releases/latest) ·
[**atroxabot.com**](https://atroxabot.com) ·
[Features](#features) ·
[Shortcuts](#keyboard-shortcuts) ·
[Build it yourself](#for-developers)

</div>

<p align="center">
  <img src="docs/screenshots/subagents.webp" width="100%" alt="AtroxaBot: an agent called Scout fixing a failing test, with two subagents at work in the conversation and the side panel showing the session's usage, the subagents, a task in the background, the plan's limits and the repository's changes">
</p>

You make agents. Each one has a name, a face, instructions and as many sessions as you like, each
working in a folder of its own (or a git worktree of its own). An agent thinks through one of your
**Claude accounts**, your **Codex**, **Antigravity** or **Grok Build account**, **Anthropic's API**, or any
**OpenAI-compatible** gateway, and
you can switch a session between them at any time.

Runs on Windows, macOS and Linux. Pure Rust, drawn on the GPU: no web view, no UI framework.

## At a glance

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/screenshots/panel-worktree.webp" alt="A session working in its own git worktree: the side panel shows its branch, two commits to merge and five changed files"><br>
      <b>Worktrees that clean up after themselves.</b> One switch gives a session its own branch and folder.
      Merged work goes by itself; uncommitted changes are never touched.
    </td>
    <td width="50%" valign="top">
      <img src="docs/screenshots/menu-provider-private.webp" alt="The provider menu of a session: two Claude accounts, OpenRouter and Codex, with the one in use ticked"><br>
      <b>Every account in one place.</b> Several Claude accounts, Codex, Anthropic's API, any gateway. Swap a
      session's provider from the top bar and the conversation goes with it.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/screenshots/limit-wait.webp" alt="A session whose account reached its limit: a row above the message box says it goes on when the limit lifts"><br>
      <b>A limit is not the end of the turn.</b> The session waits for the refill and carries on by itself, or
      moves to an account that has usage left.
    </td>
    <td width="50%" valign="top">
      <img src="docs/screenshots/queued.webp" alt="Two messages waiting in the tray above the message box while the agent runs a test"><br>
      <b>Keep talking while it works.</b> What you send waits in a tray and is read at the agent's next step.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/screenshots/tasks.webp" alt="The side panel during a turn: the agent's tasks with the second in progress, the session's usage and the repository's changes"><br>
      <b>Watch the plan unfold.</b> Its tasks, its subagents, what the session used and where your plan stands,
      beside the work.
    </td>
    <td width="50%" valign="top">
      <img src="docs/screenshots/call.webp" alt="A voice call with the agent Scout: its face, the word Speaking, and what it is saying"><br>
      <b>Or just call it.</b> It listens until you pause, answers out loud, and stops when you talk over it.
    </td>
  </tr>
</table>

## Contents

- [Install](#install) · [What you need](#what-you-need) · [Getting started](#getting-started)
- [Features](#features)
  - [Agents and sessions](#agents-and-sessions) · [Worktrees](#worktrees) ·
    [While the agent works](#while-the-agent-works)
  - [Providers and models](#providers-and-models) · [How API agents work](#how-api-agents-work)
  - [Skills, integrations and memory](#skills-integrations-and-memory) ·
    [Side panel, spotlight and statistics](#side-panel-spotlight-and-statistics)
  - [Speaking instead of typing](#speaking-instead-of-typing) · [Voice calls](#voice-calls) ·
    [The app](#the-app)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [Claude accounts and Anthropic's terms](#claude-accounts-and-anthropics-terms) ·
  [Codex accounts](#codex-accounts) · [Antigravity accounts](#antigravity-accounts) ·
  [Grok Build accounts](#grok-build-accounts)
- [For developers](#for-developers): [Build](#build) · [Layout](#layout) · [Storage](#storage) ·
  [Releases](#releases)
- [Known limits](#known-limits) · [License](#license)

## Install

Download from the [latest release](https://github.com/Atroxabot/atroxabot/releases/latest) (or from
[atroxabot.com](https://atroxabot.com)):

| System | Download | How |
|---|---|---|
| **Windows** (x64) | `AtroxaBot-Setup-x86_64.exe` | Run it. It installs for you alone (no administrator needed), adds a Start menu entry, and appears among the installed apps so you can remove it there. |
| Windows, without installing | `atroxabot-windows-x86_64.zip` | Unpack and run `atroxabot.exe`. |
| **macOS** (Apple silicon) | `atroxabot-macos-arm64.tar.gz` | Unpack and move `AtroxaBot.app` to Applications. |
| **Linux** (x64) | `atroxabot-linux-x86_64.tar.gz` | Unpack and run `./install.sh`: it puts `atroxabot` in `~/.local/bin` and the app in your applications menu. |

The releases are not code-signed yet. Windows warns the first time you run the installer (*More info*,
then *Run anyway*), and macOS the first time you open the app (allow it under System Settings, Privacy &
Security).

**Updating** is a button, never automatic: Settings, General, *Check for updates*, then *Update*, then
*Restart to update*. The app never looks for a release by itself, and only takes one that is signed with
AtroxaBot's release key (see [Releases](#releases)).

**Removing** the app leaves your agents, sessions and settings in `~/.atroxabot`.

## What you need

AtroxaBot itself needs nothing else. What you need depends on how your agents should think:

| To use | You need | Sign in |
|---|---|---|
| **A Claude account** | [Claude Code](https://code.claude.com/docs/en/setup) on this computer: *Install* in Settings, Providers puts it there | *Sign in* in Settings, Providers (`claude auth login`) |
| **A Codex account** (ChatGPT plan or OpenAI key) | The [Codex CLI](https://developers.openai.com/codex) on this computer: *Install* in Settings, Providers puts it there | *Sign in* in Settings, Providers (`codex login`) |
| **A Grok Build account** (X Subscription, SuperGrok) | The [Grok Build CLI](https://docs.grok.com/build/overview) (`grok`) on this computer: *Install* in Settings, Providers puts it there | *Sign in* in Settings, Providers (`grok login`) |
| **An Antigravity account** (Google account) | The [Antigravity CLI](https://antigravity.google) (`agy`) on this computer: *Install* in Settings, Providers puts it there | *Sign in* in Settings, Providers (`agy acp --login`) |
| **Anthropic's API** | An Anthropic API key | Paste the key in Settings, Providers |
| **An OpenAI-compatible gateway** (OpenRouter, OpenAI, Ollama, …) | Its address, and a key if it needs one | Settings, Providers |

You need only one of these.

### Do I have to install Claude Code first?

Only for Claude accounts, and AtroxaBot can do it for you. It runs the Claude Code that is installed on
your computer; it does not include its own copy, and it never signs you in itself (see
[Claude accounts and Anthropic's terms](#claude-accounts-and-anthropics-terms)). Without Claude Code,
everything else works: API providers, Codex, Antigravity and Grok Build work as usual.

While Claude Code is missing, Settings, Providers shows one row for it over the Claude accounts, with
**Install** (Settings, General has the same row under *On this computer*). It opens a terminal running
Anthropic's own installer, which downloads Claude Code from Anthropic, checks it and puts it in place; you
watch it there, and answer it if it asks anything. The row says *Installing* until then. Come back to
AtroxaBot's settings and it finds Claude Code by itself; the account then offers **Sign in**. Codex has the
same row, with OpenAI's own installer, Antigravity with Google's and Grok Build with xAI's. Nothing can be
added to a tool that
is not installed: its **Add account** shows once it is. A tool you installed from here and that has no
account yet gets the one it has in your terminal, so that signing in is all that is left.

**Add account** asks which one, when there is something to choose: *The one in your terminal* (whoever
`claude`, `codex`, `agy` or `grok` is signed in as there, with its settings) or *A separate account*, which only
needs a name and then opens the tool's own sign-in.

**Updating a tool** is in Settings, General, *On this computer*: each tool is listed there with its
version. *Update* opens a terminal running the tool's own command: `claude update` for Claude Code (which
also updates itself in the background), `codex update` for Codex and `grok update` for Grok Build.
Antigravity has no such button:
Google documents no command that updates it. AtroxaBot never updates a tool by itself.

<details>
<summary><b>Installing Claude Code, Codex, Antigravity or Grok Build by hand</b></summary>

To install it by hand instead, follow [Anthropic's setup page](https://code.claude.com/docs/en/setup). In
short:

```sh
# macOS, Linux, WSL
curl -fsSL https://claude.ai/install.sh | bash
```

```powershell
# Windows (PowerShell)
irm https://claude.ai/install.ps1 | iex
```

On Windows, use this native installer rather than npm: AtroxaBot runs `claude.exe` itself, never npm's
`claude.cmd` launcher. It finds Claude Code on your `PATH` and in the installers' usual folders (such as
`~/.local/bin`). Installed while AtroxaBot is open? Open its Settings and come back to its window: it
looks again.

Codex by hand: `irm https://chatgpt.com/codex/install.ps1 | iex` on Windows,
`curl -fsSL https://chatgpt.com/codex/install.sh | sh` elsewhere (OpenAI's native installers; npm's
`npm install -g @openai/codex` works too).

Antigravity by hand: `irm https://antigravity.google/cli/install.ps1 | iex` on Windows,
`curl -fsSL https://antigravity.google/cli/install.sh | bash` elsewhere (Google's native installers).

Grok Build by hand: `irm https://x.ai/cli/install.ps1 | iex` on Windows,
`curl -fsSL https://x.ai/cli/install.sh | bash` elsewhere (xAI's native installers, which put `grok` in
`~/.grok/bin`). npm's `@xai-official/grok` installs a `grok.cmd` launcher on Windows, which the app does not
run.

</details>

Your first Claude account in AtroxaBot, "Claude", is the Claude Code you already use: whoever `claude` is
signed in as in your terminal, with your skills, plugins and settings. Add more accounts (work, personal)
in Settings, Providers. A plugin Claude Code could not load is said once in a notice, with why.

### Optional

- **Git**, for worktrees, the side panel's view of your repository, and skills from repositories outside
  GitHub.
- **GitHub CLI** (`gh`), signed in, for the side panel to show the pull request a branch is on, and for a
  pull request's card in the conversation to show its title.
- **Git for Windows**, on Windows: API agents run their commands in its Git Bash (never WSL's). Without it
  they use PowerShell.
- A **Fish Audio** or **ElevenLabs** key, for voice calls (Settings, Voice). Speaking instead of typing
  needs none: its models are downloaded in the app, when you ask.

## Getting started

1. **Make an agent.** The first start opens the agent editor: give it a name, instructions, a provider and
   how much it may do alone. Ctrl/Cmd+Shift+N makes another.
2. **Pick a folder.** The folder chip at the right of the top bar says where the session works.
3. **Talk to it.** Type below and press Enter. The model and effort sit under the message box, at the
   right; files go in with the paperclip at the left.

## Features

### Agents and sessions

- **Agents.** An agent is a name, a face (drawn in its colour, or a picture: click the face in its
  editor), instructions, a provider, how much it may do alone, whether it keeps notes, and a voice. The
  sidebar lists them, with the selected one's sessions under it. The pen on an agent's row edits it.
- **Sessions.** Every agent has as many sessions as you like (Ctrl/Cmd+N starts one). Replies show as
  Markdown with highlighted code and a copy button, reasoning folds away, and every tool call is a row
  that opens to its input and output. Text can be selected with the mouse, across messages too.
  Sessions are saved as they go and reopen where they were. Click the title in the top bar to rename a
  session (Enter keeps the new name, Esc the old one).
- **Pictures in replies.** A picture on disk that a reply shows (`![what](path)`, its path from the
  session's folder or in full, or a code span that is such a path) appears under the paragraph that
  shows it: side by side at their own proportions, a row as tall as fills the width (at most 300
  points), no picture larger than it is. A click opens it over the screen. Agents are told to show a
  picture this way. One that is not there stands as its path; one online is a link to it, never
  fetched; one on another computer (`\\host\share`) is never looked up.
- **Files in replies.** A link in a reply to a file or folder (`[page](theme-options.html)`, its path
  from the session's folder or in full, a `file:` URL, or with a line after it: `main.rs:12`, `#L12`) opens
  it, and so does a code span that names one that is there (`` `src/main.rs` ``), which shows as a link.
  A folder opens in the file manager, a picture the app shows over the screen, and a file of a kind
  that only shows (a page, a picture, a PDF, text, an office document without macros:
  `platform::opens_itself`) in the program you chose for it. Anything else (a program, a script, a
  shortcut, source code that a double-click may run) is shown selected in its folder, never started: a
  reply's words may come from a page the agent read. A link to a file that is not there says so.
  Agents are told to link a file this way.
- **Edits as a diff.** A call that changes a file (Claude Code's `Edit`, `MultiEdit` and `Write`, an API
  agent's `edit` and `write`, a Codex file change) says on its row how many lines it added and removed,
  and opens to those lines: what went in red, what came in green, the lines it only quoted to find its
  place between them. An edit that failed opens to what it tried and why it failed. Under a turn that
  changed files, a line lists them with their counts (a subagent's included); a click on one shows all
  the turn did to that file. This is read from the agent's own edits: what a command it ran changed is in
  the side panel's git view.
- **Pull requests in the conversation.** When the agent opens, merges or closes a pull request, a card
  says so where it happened: its title, *Opened*, *Opened as a draft*, *Merged* or *Closed* in the colour
  the side panel uses for that state (merged is purple), and the repository with its number. A click
  opens it on GitHub. It is read from the call itself, and only from one that succeeded: `gh pr create`,
  `gh pr merge` and `gh pr close` in a command (also in a chain of commands, behind `cd`, or handed to a
  shell as Codex does with `bash -lc`), and the GitHub MCP server's `create_pull_request` and
  `merge_pull_request`. `gh pr merge --auto`, `--web` and a dry run show nothing, since nothing happened
  yet; nor does a merge whose failure the rest of the command could have hidden (`gh pr merge 5 | tee
  log`, `gh pr merge 5; true`), unless what it printed says it went through. A merge that named no pull
  request takes the one its own command opened just before (an agent that opens and merges in one go
  cannot name it yet), or else the one the conversation opened, when it opened only one in that
  repository; where neither says which it was, no card is shown, since it could say nothing and open
  nothing. What the call did not say (the title of a pull request merged by its number or its branch) is
  asked from `gh pr view` once; until then a card names the branch.
  That is asked only for a command that ran in the session's folder, where a number means that pull
  request, and for a page on GitHub itself (github.com, or a company's `*.ghe.com`): a command that went
  to another folder or named another repository keeps the card the call made. Without `gh` the card
  shows what the call said.
- **Diagrams.** A ```` ```mermaid ```` block in a reply is drawn as a diagram, by the app's own renderer
  in the theme's look: no browser, no web view, nothing downloaded. Thirteen kinds are read, in
  Mermaid's own syntax, which every model writes: flowcharts (`flowchart`, `graph`: every shape, line
  kind, subgraph, `classDef` and `style`), sequence diagrams, state diagrams, class diagrams,
  entity-relationship diagrams, Gantt charts, timelines, user journeys, mind maps, pie charts (drawn as
  rings), XY charts (bars and lines), quadrant charts and git graphs. Every agent is told so in one
  line of its system prompt (some fifty tokens: the kinds, and to keep a diagram small), so asking
  "draw it" is enough.
  - Colour is the app's, and says something: the parts of a whole each have one (the slices of a ring,
    the series of a chart, the branches of a git graph and of a mind map, the actors of a journey, the
    sections of a timeline), a Gantt chart tells what is being worked on from what is planned, done or
    critical, and each group of a flowchart, a class, a state or an entity diagram stands on a breath
    of its own. Each theme has eight, chosen so that neighbours stay apart for eyes that do not tell
    red from green; a ninth part is a grey, never a made-up colour, and what is coloured is always
    named beside it. An agent writes no colours for this.
  - The card says the kind, and *Copy* gives the diagram's text. A diagram wider than the conversation
    is made smaller as far as it stays readable, then scrolls sideways.
  - A click on it, or on the arrows in its corner, opens it large: the wheel zooms around the mouse,
    dragging moves it, a double click or `0` fits it again, `+` and `-` zoom, Esc closes.
  - A line the app does not understand is left out and the rest is drawn: the card says how many
    lines were left out, and resting the mouse on that says which and why. Mermaid's own renderer
    shows an error in place of the whole diagram.
  - While the agent is still writing a diagram, it shows as the text it is; it is drawn once the block
    is closed. A block that names a kind the app does not draw stays a code block.
  - Colours a diagram asks for itself (`style`, `classDef`) are kept, and a sequence diagram's
    `rect rgb(...)` is laid faintly behind its messages. Words on such a
    fill take the colour asked for them, or light or dark, whichever is read best; a colour for words
    alone is not taken, since on the theme's own ground it might not show. `click` lines do nothing: a
    diagram starts nothing.
  - A git graph shows the ids its text gives; a commit without one is a dot, not a made-up number.
- **Find in a session** (Ctrl/Cmd+F). A bar at the top of the conversation finds what you type in
  everything the conversation shows, whatever its case: every place is washed, the one in hand more
  strongly, with how many there are. Enter or the down arrow goes to the next, Shift+Enter or the up arrow
  to the one before, around the ends; Esc closes it. Text marked in the conversation is looked for
  straight away. Reasoning and a tool's details are searched once they are open.
- **Earlier messages.** In an empty message box the up arrow brings back the last message you sent in the
  session, and again the one before; the down arrow comes forward again. Once you change what came back,
  the arrows move the caret as ever.
- **A long message.** The message box grows to eight lines, then scrolls: with the wheel or the bar at its
  right, and back to the caret as soon as you type or move it.
- **Sidebar order.** A session stays where it is, however busy it gets: a new one starts on top, and you
  drag one up or down to put it where you want it. That order is remembered.
- **Fork a session.** Under a reply, beside its copy button, the fork icon opens a session of its own that
  holds the conversation up to that reply; beside a message of yours it opens one that ends just before
  it, with the message back in the message box to be written again. The fork is a session of the same
  agent, first in its list and marked with the fork icon, in the same folder, with the same provider,
  model and effort; the session it came from stays as it is, and a line in the fork says where it came
  from. What was used before the fork stays counted in that session: the fork's tokens and cost are its
  own. What the agent knows there depends on its provider:
  - A Claude account copies its own record of the conversation up to that point (Claude Code's
    `--fork-session` with `--resume-session-at`), reasoning included, at the fork's first message.
  - An API provider reads the same entries again, under the system prompt the session began with, so
    what the provider cached of them serves both sessions.
  - Codex, Antigravity and Grok Build are told what was said along with your first message, as an
    account is that takes a session over: they know the conversation, not their own reasoning in it.
  - A session in a worktree forks into a worktree of its own, made at the fork's first message from
    what the first has **committed**: its uncommitted changes stay where they are.
- **Where the model changed.** When a message goes with another model, effort or provider than the one
  before it in the session, a line in the conversation says so (*Sonnet 5.5 · High from here*), so a long
  session shows which part was thought with what. The first message says nothing; neither does a
  session that goes on by itself after a usage limit.
- **A folder per session.** Click the folder chip for the folders used lately, or to choose another. A new
  session starts in the folder the agent's last one worked in.
- **Drafts.** A message typed and not sent stays with its session until the app quits, attached files
  included.
- **Files and pictures.** Add files with the paperclip, by dropping them on the window, or by pasting
  (Ctrl/Cmd+V) a copied picture or copied files. They ride under the message as pills (a click takes one
  off) and show in the conversation with it. A picture (PNG, JPEG, GIF or WebP) goes to the model, so it
  sees it; any other file is named to the agent by its path, and the agent reads it with its own tools. A
  picture larger than a model is shown anyway (over 2000 pixels a side, or 3.5 MB) is sent as a smaller
  copy, made once and kept in the app's folder: a screenshot stays a PNG, a photo becomes a JPEG. That
  costs fewer tokens and no detail the model would have seen. A click on a picture in the conversation opens it over the screen, as large as fits but never
  larger than it is; a click beside it, the cross or Esc puts it away.
- **`@` for files.** Typing `@` lists the files of the session's folder (what git tracks or would;
  without a repository, what is there, short of hidden and dependency folders). Type on to narrow it,
  arrows move, Tab or Enter writes the file's path into the message, Esc closes the list. `@../` goes up
  out of the folder: it lists what is in the folder above, one level at a time, and taking a folder there
  lists what is in it (hidden ones show once you type a `.`).
- **`/` for commands and skills.** Typing `/` lists them; arrows move, Tab or Enter takes one.
  - `/clear` empties the session: its messages are deleted, the agent starts over with an empty context
    (on an API, with a new system prompt), and what it left running in the background is stopped. The
    session keeps its place, its folder and its name (one you gave it; a name taken from the first message
    goes until the next message names it).
  - `/compact` has a Claude account summarise its context. On an API the app summarises it, as a turn of
    its own that adds no message.
  - Every command and skill Claude Code offers (yours included) is there by name, and the library's
    skills before its process has listed them. On an API the library's skills are, and `/<skill>` tells
    the agent to load that one.
  - The closest comes first: the name itself, then what starts with what you typed, then a plugin's
    skill whose own name does (`/clean` finds `fstack-extras:cleanup`), then what only holds it. A
    plugin's skill sent by its own name (`/cleanup`) goes by its full one, when no command is called
    that and only one plugin has it.

### Worktrees

The folder menu has a switch, *Work in a worktree*. The session then works on a branch of its own
(`atroxabot/<what it is about>-<id>`), checked out in a folder of its own under `~/.atroxabot/worktrees/`,
so several sessions can change one repository without touching each other or your checkout.

- It is chosen before the session's first message, and made when that message goes. An agent's next
  session starts the way its last one did.
- The agent is told where it is and to commit there. The top bar shows the folder the worktree stands
  for, with a branch icon; the side panel says what it came from and how many commits are still to merge.
- **Local files** (`.worktreeinclude`). A worktree holds what git checks out, so a local `.env` would be
  missing. Name such files in a `.worktreeinclude` at the top of the repository, one pattern a line as in
  a `.gitignore` (`.env`, `config/*.local`, `certs/`): every worktree made of the repository gets a copy
  of those of them that git ignores, from the checkout the session was started in, and gets them again
  when it is made again. They are copies, so a session cannot change yours; a file git tracks is never
  written over; and at most 2,000 files and 256 MB are copied (a notice says when more was named). The
  app runs no setup command by itself: the agent installs what a build needs, asked as for any command.

Worktrees clean up after themselves (Settings, Worktrees):

| When | What happens |
|---|---|
| Its work is **merged** into the branch it came from (fast-forwarded, merged or squashed, into the local branch or what it tracks) | It goes at once, with its branch. |
| Nothing is uncommitted and its session was **unused** for a while (three days, or a day, a week, a month or never) | It goes. Its branch stays while it holds commits that are not merged. |
| That session is used again | Its worktree comes back in the same folder: from its branch, or from the branch it came from as that is now. |
| It has **uncommitted changes** | Never removed by itself. |
| Its session is **deleted** | It goes with it. The armed delete button says how many changes go too; changes it did not know of are kept, as a folder the settings list. |
| A folder is left **without a session** (after a crash, say) | Removed when clean; listed with its size and a remove button when not. The app's branches that nothing uses are deleted once merged, and git's records of folders that are gone are pruned. |

This runs when the app starts, when you come back to its window (at most once a minute), and from
*Clean up now*. Nothing touches a worktree while a turn or an agent's process works in it. The settings
page lists every worktree on disk, with what it holds and how much room it takes.

### While the agent works

- **Messages while it works.** The message box stays open. Enter puts what you wrote in a tray above the
  message box, and the agent reads it at its next step, as soon as the tools it is running are done, then
  carries on (the message appears in the conversation where it was read). If the turn ends first, it is
  the next message; several waiting go as one. Until the agent has it, a waiting message can be edited
  (the pen puts it back in the message box) or removed.
  - *Send now* (Ctrl/Cmd+Enter) stops the step in progress, so the agent reads it at once, with
    everything it did so far.
  - Stop (Esc) stops the turn and puts what waits back in the message box. On a Claude account a
    subagent or a command sent to the background goes on: each is stopped on its own, from its row in
    the side panel.
  - Stop always ends a turn: one that has not stopped a few seconds later is ended by Stop pressed
    again. The app then lets go of whatever runs it and no longer hears it; an account's process is
    closed, with all it ran in the background, and the next message starts another that takes the
    conversation up again.
  - A command (`/compact`) waits for the turn to end.
  - On a Claude account this is Claude Code's own queue: the app hands a message over while a tool runs,
    and Claude Code says when it takes it in. Claude Code also carries on by itself when something sent to
    the background (a subagent, a command) ends after the turn did: a line in the conversation says what
    ended, and the agent shows it is working from the moment Claude Code runs again ("Thinking…" while it
    reasons, since summarised reasoning only arrives once it is done).
- **Approvals.** A call that needs your approval waits on a card above the message box: Enter allows it,
  Esc denies it, *Always allow* stops asking for the session. *Always allow* shows only where it can: Claude
  Code offers a rule to save only when that rule would allow the call again, and without one it would be a
  second *Allow*. On a Codex account the button says what it covers where that is more than the very same
  command: *Always allow git add* stands for every `git add` until Codex is started again (Codex itself
  would ask again for the next file). That is for one plain command of a program whose first words say what
  it does (`git`, `cargo`, `npm`, `gh` and the like); anything strung together or redirected is asked about. To say why not, write it in the message box first: *Deny with reason* (or Esc) then gives
  the agent your words with the no, so it knows what to do instead, and the box is empty again. Codex takes
  no words with a no; there they follow it as a message. A call you denied says *Not run* in the
  conversation, not that it failed; so does one Claude Code turned down itself (a rule, *Read only*, or
  auto mode's classifier).
- **What an MCP server asks.** An MCP server of a Claude account's session can ask you something
  itself: its request comes on the same cards, under the server's name and in its own words. A form is
  asked as questions (a choice as its options, yes or no as two, text as a line to type in) and your
  answers go back as the values it asked for; a page to open (to sign in, say) is an approval whose
  *Open* opens it in your browser (only an `http(s)` address opens); a bare go-ahead is an approval. A
  no, or Esc, tells the server only no: what is in the message box stays for the agent.
- **Autonomy**, set in the agent's editor:

  | Level | Claude account and API | Codex account |
  |---|---|---|
  | *Ask first* | Reads freely; asks before it changes files, runs a command or goes online. | Asks before any change or command. |
  | *Edit freely* | Also edits files in its folder without asking; still asks for commands. | Works freely in the folder, inside Codex's sandbox; asks for what reaches beyond it: other folders, the network, and what git keeps (`git add`, a commit). |
  | *Auto* (a new agent's) | On a Claude account, Claude Code's auto mode: it asks only about what its classifier is unsure of. On an API, as *Edit freely*. | Works freely, without a sandbox. A command Codex takes for dangerous (deleting a folder by force, say) is decided by Codex's own review, not asked; what it refuses says *Not run*, with why. Not everything that loses work counts as dangerous: `git reset --hard` just runs. |
  | *Full autonomy* | Never asks. | Runs without sandbox or questions. |
  | *Read only* | Looks but never touches: what would need approval is refused. | Refuses what would change something. |

  An Antigravity account asks about what it does, and the level answers for you: reading and searching
  files at every level; changes to files in the session's folder (and the agent's notes) from *Edit
  freely* on; everything at *Full autonomy*; and at *Read only* whatever is not reading is refused. What
  is left is asked: commands, going online (a web search too), and a tool of an MCP server. *Auto* uses
  Antigravity's own Auto mode where the account offers it (Antigravity 1.5.4 and later, not on every
  account): its review lets through edits and what it finds safe, and whatever it still asks about is
  yours to decide, a read included. Where it is not offered, *Auto* is *Edit freely*.

  A Grok Build account is answered the same way at *Ask*, *Edit freely* and *Read only*. How much Grok may
  do is said on its command line as it starts, so that its own settings cannot loosen it: *Auto* starts it
  in its own auto mode, whose review lets through what it finds safe (what it still asks is yours), and
  *Full autonomy* with `--always-approve`. A grant that stops asking is only ever given for the session:
  Grok's other "always allow" answers keep a grant for the whole project in its own settings, which the app
  never chooses.

  The app's own data folder, which holds your API keys, is off limits to every agent's file tools.
- **Questions.** When an agent asks you something (Claude's `AskUserQuestion`, or an API agent's `ask`:
  say "interview me"), a card over the message box shows one question at a time with its options. Click
  or press an option's number to pick it, or type an answer of your own. Enter goes on, and sends once
  every question is answered; Tab moves between questions; Esc dismisses. An answer Codex asks for as a
  secret shows as stars while you type it, is neither shown in the conversation nor saved with it, and,
  like an API key in the settings, cannot be copied or cut out of its field.
- **Subagents.** An agent that delegates shows each subagent as a card in the conversation (what it is
  for, what it is doing, and what it took), and the side panel lists the turn's subagents under the tasks,
  each with how it is doing; above them, on a Claude account, those of earlier turns still at work (a
  helper sent to the background keeps working after you write again, and the agent may only send it a
  message, whose row says what about), for as long as Claude Code lists them as running in the
  background. A click on either opens the subagent's own conversation in the session's
  place (what it was asked, what it said and thought, and every tool it called), under a bar that leads
  back. Sending a message takes you back to the conversation too. On a Claude account a subagent at work
  can be stopped on its own: its row in the side panel shows a stop under the mouse; the turn and the
  other subagents go on. A subagent taken up again by a message to it stays the same card: what it then
  says and does goes on in it.
  An agent on an API starts its own with its `agent` tool. Each works on its brief in a conversation of
  its own with the agent's tools (it cannot ask you anything, keep a task list or start subagents), on the
  same system prompt and tool list, so the provider's cache serves them all. Several started in one reply
  work side by side; what they would need your approval for is asked as the agent's own calls are; what
  they use is counted in the statistics.
- **Tasks.** When an agent keeps a task list (Claude Code's `TaskCreate` and `TaskUpdate`, `TodoWrite`, or
  an API agent's `todo`), the side panel shows what is done, what it is doing now and what is still to do,
  and the conversation names the task in hand. Rest the mouse on a task that is cut short (or that the
  agent described) to see it whole. Claude Code gives an app's session those tools only when they are
  named as allowed (`--allowedTools`), so AtroxaBot names them.
- **Suggested next message** (Claude and Codex accounts). After a reply, the account guesses what you
  will write next, and the empty message box shows it a shade lighter, with a *Tab* key beside it. Tab writes it in,
  to send or change (the key beside it is only a hint: a click in the box never takes it); Esc puts it
  away; typing hides it. It goes when the next turn starts and is not saved. Each guess is a small extra request on the account, mostly read from the
  prompt cache; Claude Code skips it early in a session, when the cache has gone cold, when the account is
  near its limit or on extra usage, and more often when its guesses go unused. Codex guesses when the
  app asks it to (its experimental `thread/sample`, Codex 0.165 and later; an older one just shows none):
  the app asks after a turn that ended well, while the session waits for you with nothing in line and
  every window of the plan is under nine tenths, and withdraws the question when you write first. There
  too it is one small request, read mostly from the conversation's cache, put to a copy of the
  conversation that Codex throws away: nothing is added to the thread and no tool runs. What it used is
  counted in the statistics. Turn it off in Settings, General, *Suggest what to say next* (a session's
  Claude Code then restarts without it at its next message; Codex is simply no longer asked). Not offered
  for API providers, where every guess would be a request the app pays for, nor for Antigravity and Grok
  Build, which are never sent anything a person did not send.

### Providers and models

Each session has its own provider, model and effort.

- **Providers.**
  - **Claude accounts**: the Claude Code you installed, driven with the Claude Agent SDK's protocol, with
    its own tools, permissions, subagents, skills and MCP servers. Several accounts are kept apart; see
    [Claude accounts and Anthropic's terms](#claude-accounts-and-anthropics-terms).
  - **Codex accounts**: the Codex CLI you installed, driven through its app server, with its own tools,
    sandbox, approvals and sub-agents. Several accounts are kept apart; see [Codex accounts](#codex-accounts).
  - **Antigravity accounts**: the Antigravity CLI (`agy`) you installed, driven through `agy acp`, with
    its own tools and models. Several accounts are kept apart; see
    [Antigravity accounts](#antigravity-accounts).
  - **Grok Build accounts**: the Grok Build CLI (`grok`) you installed, driven through `grok agent stdio`,
    with its own tools and models. Several accounts are kept apart; see
    [Grok Build accounts](#grok-build-accounts).
  - **Claude API**: Anthropic's Messages API with your key.
  - **OpenAI-compatible**: OpenRouter, Inworld, OpenAI, Ollama, or any other Chat Completions gateway.

  Click a provider's name in the settings to rename it, the first Claude account included.
- **Swapping provider.** The chip in the top bar swaps the open session's provider; the agent's editor
  sets where its next sessions start (a new session starts on the provider picked last). Each session
  keeps the provider it was left on, so swapping in one leaves the agent's other sessions where they are,
  and going back to a session goes back to its account and the conversation that account holds. An
  account that never saw the conversation, or missed a turn of it that went through another provider, is
  handed what was said so far. Moving to another
  account of the same kind (one Claude account for another) keeps the model where that account offers it
  too, also when it was the old account's default (each account's default is its own, from its plan or
  what `/model` set in it). The effort always goes along, also one you never picked yourself. A message after the switch goes
  to a Claude Code started for the new account, even if the old one was still answering.
- **Models from the provider.** The model menu under the message box lists what the provider offers: a
  Claude account's list comes from Claude Code: every model it lists for the account, the current ones
  first and the earlier versions of a family under *More models*, which opens them to its right (asked when the app starts, and told anew by
  each session as it starts, since Claude Code's list changes while the app runs), a Codex account's from Codex (each with its efforts and the effort Codex gives
  it by default), an Antigravity account's from Antigravity (as it was last asked: the refresh icon in
  Settings, Providers asks again), a Grok account's from what `grok models` lists (each model's levels as
  its sessions said them), an API provider's from its `/models`. The provider's default is used until you pick
  another, and any model id can be typed. A Claude account is always told the model the menu shows, by name:
  its default as another alias Claude Code lists for it (`opus`), or in full. Left to itself, Claude Code
  would answer with what its own settings name (`/model` in a terminal, `ANTHROPIC_MODEL`), which the menu
  cannot see.
- **Effort.** The same menu sets the effort, always one of the model's own levels. Opus, Haiku and Fable
  start at medium, Sonnet at high. Switching models keeps the effort you picked; a model that lacks it
  uses its usual level until you are on one that has it again. A model that takes no effort shows none.
  Picking an effort closes the menu. A session shows its own model and effort as it opens, before its
  messages are read, and a new session starts with the last ones picked. A session moved to another kind
  of provider takes that provider's default model, at the effort it had where that model takes it. On a
  Claude account another model or effort goes to the Claude Code that is already running (as its own
  `/model` does), so nothing is started again and what it runs in the background stays.
- **When an account runs out** (Settings, Providers). When a Claude, Codex, Antigravity or Grok account's usage limit stops
  a turn, the session can:
  - *Wait for limit refill* (the default): it goes on by itself a minute after the limit lifts, so you can
    walk away. When the provider did not say when, it tries again every 15 minutes.
  - *Continue using different account*: it moves at once to another signed-in account of the same kind
    that has usage left, the least used first, keeping its model and effort, and that account is handed
    the conversation. The agent's next sessions start there too; its other sessions stay where they are.
    With none left, it waits for the first to lift.
  - *Stop*.

  A model's own week (Fable's, say) stops only that model: an account whose Fable week is full still has
  usage for Opus, so a session on Opus neither waits for it nor passes it over.

  An Antigravity account's session always stops, whatever is chosen here: Google's terms want a person
  to send every message, and forbid changing accounts automatically (see
  [Antigravity accounts](#antigravity-accounts)). A Grok Build account's does too, until xAI says
  otherwise (see [Grok Build accounts](#grok-build-accounts)).

  A session you moved to another account while its turn ran goes on there at once when the old one
  runs out, whichever of these is chosen; with that one out too, the choice above goes for that one.

  While it waits, a row above the message box says when it goes on, with *Continue now* and a button to
  cancel; what you sent meanwhile waits there and goes with it. A line in the conversation says why it
  went on and on which account, and the agent is told it was cut short and to carry on; nothing is written
  in your name. Whatever you do first wins: sending a message, switching the session's provider, or
  clearing or deleting the session cancels the wait. A session the limit stops five turns in a row stops
  trying. The app wakes for it while it is in the tray; a wait does not outlive the app.
- **Plan limits.** For a Claude account the side panel shows where the plan's limits stand, for the account
  the top bar names: the 5-hour and weekly windows, the week of a model that has one of its own (Fable),
  and when each starts over. Each reply brings the windows its turn counted against; besides, the app asks
  Claude Code for the whole picture (its own `/usage`, which uses nothing), so a model's week stays right
  while you use another, and a limit reset on claude.ai shows. It asks only about limits on screen, and
  seldom: when the panel shows them while the window is in front and they were last asked about ten
  minutes ago or more, when you come back to the window, when the statistics open, and when you click the
  refresh icon by them. Nothing is asked on a timer. A small mark on each bar stands where the time is:
  how far its window (five hours, a week) has run. Usage left of the mark will last until the window
  starts over, usage past it will not at this pace; rest the mouse on a bar for both in numbers. The
  statistics show the same mark. A limit that turns out to have lifted lets the
  sessions waiting for it go on. Numbers ten minutes old or more say since when. Anthropic calls that
  request experimental: should Claude Code stop answering it as the app expects, the panel says *Not
  checked: Claude Code's /usage has changed* (its answer on the line's tooltip, and in the log), the
  numbers come with replies only, and the app needs an update; the app does not ask again by itself until
  it starts again. A used-up window says *Limit reached* and when it starts over. A session that runs
  into a limit says so in its conversation, and in the row above its message box when it waits; no notice
  is put over the session for it. A Codex account's limits show the same way, as Codex reports
  them (when the app starts, with each turn, and when they are asked about as above). An Antigravity or
  Grok Build account shows none (see [Antigravity accounts](#antigravity-accounts) and
  [Grok Build accounts](#grok-build-accounts)).
- **Provider marks.** A provider wears its platform's logo (Claude, Anthropic, OpenAI, OpenRouter, Meta,
  Gemini, Mistral, Ollama; Antigravity's in its own colours), in the platform's colour where it has one;
  others (Grok Build among them) get an icon. The marks are
  their owners' trademarks, shown only to say which platform a provider is. To use a picture of your own,
  put an image (`png`, `jpg` or `webp`) in `~/.atroxabot/icons/` named after the provider: `claude`,
  `codex`, `antigravity`, `grok`, `anthropic`, or the name in an API's address (`openrouter`, `openai`, …).

### How API agents work

With an API provider, the app runs the agent loop itself, with its own tools: `read`, `write`, `edit`,
`list`, `search`, `shell` (with `job` for what runs in the background), `fetch`, `todo` (its task list),
`ask` (a question to you), `agent` (a subagent), `skill` (with skills installed) and, on the Claude API,
Anthropic's web search and fetch.

- **Commands** run in bash: on Windows, Git for Windows' Git Bash when it is installed (never WSL's), else
  PowerShell 7, else Windows PowerShell; elsewhere bash, or `sh`. One that keeps running (a server, a
  watcher) goes to the background: its output goes to a file in the temporary folder that `job` reads,
  and it is stopped, with whatever it started, when its session is cleared or deleted and when the app
  quits. A command that runs too long or is stopped is ended with whatever it started too.
- **Few steps, few tokens.** `search` takes a regular expression, skips what `.gitignore` excludes, and
  can name the matching files alone or show lines around a match. `edit` makes several changes to a file
  at once (all or none), answers with the lines that changed, and says when the file changed on disk since
  the agent read it, which `write` then refuses to replace. A command's long output is cut to its start
  and, mostly, its end, and kept whole in a file in the temporary folder that the agent can search (the
  last twenty; a later run of the app removes those older than a day). Calls of one reply that only look
  (`read`, `list`, `search`) run side by side.
- **Pictures.** `read` shows a picture (PNG, JPEG, GIF, WebP, up to 3.5 MB) to a model that takes
  pictures. It is kept with the session, so every later request sends the same bytes; a model whose
  provider refuses one is shown none from then on.
- **A failed request** is sent again up to four times, as long as nothing of the reply was shown: after a
  dropped connection, a rate limit, a conflict or a server's error, or not when the server says it is of no
  use (`x-should-retry`). It waits as long as the server asks (at most ten minutes), else 2 to 30 seconds. A
  server's error that stays is shown with the server's name for the request, which its support asks for.
- **Each provider in its own way.**
  - Anthropic's API gets Messages: the prompt cache, Claude's thinking replayed unchanged, old tool
    results cleared once the context passes 100,000 tokens (at least 20,000 at a time, the latest eight
    kept, and never your answers, the task list, a skill or a subagent's answer), and the conversation
    summarised by the server near its limit.
  - OpenAI gets its Responses API with nothing stored on its side: a reasoning model's encrypted
    reasoning goes back with its reply, so it keeps it between tool calls, and the session's id keeps the
    conversation on OpenAI's cache.
  - Every other provider gets Chat Completions, and a reply goes back to the model as it arrived, its
    reasoning included (DeepSeek's and Moonshot's `reasoning_content`, which DeepSeek requires, and
    OpenRouter's `reasoning_details`, which carry Gemini's thought signatures). OpenRouter is also asked
    to cache Claude (which it does not by itself), given the effort in its own field, and told the
    session's id, so the conversation stays with the provider that holds its cache.
- **Full context.** A context that fills up is summarised: what came before the prompt when a turn
  begins, and mid-turn everything, the turn's own work included, after which the agent carries on. A
  provider that names its window when it is exceeded is believed from then on.
- **A fixed system prompt.** An API agent's system prompt (its instructions, its folder, a worktree, its
  tools, the project's instruction files and its notes) is made at the session's first turn and kept with
  the session, so the cache stays valid, and so does Claude's kept reasoning, which Anthropic refuses
  under a changed prompt. A change to the agent or its notes reaches a session after `/clear`, and every
  new one. Should Anthropic refuse a session's kept reasoning all the same (one saved by an older version
  of the app), its replies go back as plain text from then on.
- **Project instructions.** An API agent is given the project's instruction files, which Claude Code and
  Codex read by themselves: `AGENTS.md`, `CLAUDE.md` and `.claude/CLAUDE.md` in each folder from the top of
  the git repository down to the session's folder (outside a repository, that folder's own), up to 24 KB,
  the nearest last; the same text under two names is given once.

**Token discipline**, on every provider: a session's system prompt and tool list do not change and its
history is only added to, so every request reuses the provider's prompt cache. That holds for accounts
too: what a Claude or Codex session is told of the agent's notes is what they said when the session
began (or was given a folder of another project), kept with the session, so a process started again later (after the app restarted, or after it
was closed for idling) takes up the conversation under the same prompt and the cache still serves it.
An account's process is not closed the moment you look at another session: it stays for 15 minutes
after you left a session with nothing to do (the three left last, at most), so coming back answers at
once. On Windows the agents' processes, and whatever they run, end with the app, also when it crashed or
was ended in the Task Manager (a job object, `platform::tie_children`); what it opens for you (a link, a
terminal to sign in, the next version after an update) stays. Tool outputs are bounded
(long files read in pages, long outputs cut in the middle, both saying so). Claude's thinking is replayed
unchanged, so it keeps its reasoning between tool calls. Long conversations are summarised: by Anthropic's
server-side compaction on its own API, by a request of the app's elsewhere.

### Skills, integrations and memory

- **Skills** (Settings, Skills). Folders of instructions (a `SKILL.md` and the files it needs) that every
  agent has, on every Claude account and every API provider. An agent sees each skill's name and
  description and reads the rest only when a task calls for it.
  - Skills come from repositories. Anthropic's `anthropics/skills` is listed from the start; *Add
    repository* takes `owner/repo` (with `#ref` or `@ref`), a GitHub page (`…/tree/<branch>/<folder>`
    too), any Git address, or a folder on this computer, the way Claude Code's `plugin marketplace add`
    takes them.
  - A repository opens to what it offers: a Claude Code plugin marketplace
    (`.claude-plugin/marketplace.json`) is read as Claude Code reads it, its skills grouped by plugin, and
    a plugin it lists from another repository opens in turn; any other repository is searched for
    `SKILL.md` files. GitHub repositories come as GitHub's own archive and need no Git (a private one is
    fetched with your Git and its sign-in, over HTTPS or SSH); other repositories need Git.
  - *Install* copies a skill into the library; when its repository changed it since, the skill offers
    *Update*. An update replaces the skill's folder, so a file its repository dropped goes with it, and
    a skill its repository renamed or moved is replaced by the new one rather than kept beside it. One
    its repository no longer has says so (*No longer in its repository*) and stays until you remove it.
  - From two skills to install or update, a repository's page has *Install all* (*Update all* when
    every one is an update; with a filter typed, *Install these*: only what the filter shows), and the
    list of installed skills has *Update all*. One that fails does not stop the others.
  - A Claude account gets the library as a plugin for the session (`--plugin-dir`), so its skills are
    also listed as `library:<name>` there. An API agent gets a `skill` tool that lists them and loads one,
    and may read a skill's files. A change reaches an agent's next session (an API session keeps the
    skills it started with while the app runs, so its tool list stays the same). Skills installed in
    Claude Code itself, and a project's own `.claude/skills/`, still work on Claude accounts.
- **Integrations** (Settings, Integrations). MCP servers, local commands or remote addresses, whose tools
  every agent gets. Claude accounts also keep what each account has: the connectors added on claude.ai
  (Gmail, Drive, Slack, …) and the servers set up in Claude Code itself. The same page lists those per
  account, as Claude Code reports them (`mcp_status`, asked without sending a message, so nothing is
  used): which are connected and with how many tools, which failed, and which are still to connect on
  claude.ai (a button opens its connector page). They are only shown: they belong to the account, and
  only its own sessions get them.
- **Memory.** An agent can keep notes between sessions, in files of its own that it updates itself: one
  for what holds everywhere (who you are, how you like to work), and one for each project, which is the
  folder a session works in (for a session in a worktree, the repository's). A session is given the
  agent's own notes and those of its project, never another project's, and every session of that agent
  in that folder shares them. At most 12 KB ride along, the newest: up to 8 KB of the project's, and of
  the agent's own what that leaves. An agent whose notes grew past that is told so, to read the rest
  when it matters and to condense them; one whose own notes still hold every project (they were one
  file once) is told to move what is about the project it is in, and to leave the rest for the sessions
  of the others. Notes go with what they belong to: an agent's with the agent, a project's with the
  agent's last session in that folder, which the armed delete button says. Nothing else removes them:
  an agent whose memory is switched off keeps what it noted, and while some saved sessions cannot be
  read no project's notes go with a session, since one of those may be in it. A session without a
  folder has no project, and its agent keeps one file, as before.

### Side panel, spotlight and statistics

- **The side panel** (the last icon of the top bar). Where the window is too narrow to set it beside the
  session, it floats over the session under the top bar; Esc or a click outside it puts it away. Taller
  than the window, it scrolls as one, its changed files with the rest.
  - What the session used and how full its context is. The tokens are those of every request made for
    it: each step of a turn reads the conversation again, and its subagents make requests of their own.
    The context is what the next request reads. Both move while a turn works, however long it takes: a
    Claude account's requests are counted as their messages come (each once, a subagent's under its own
    model), Codex's as it reports them, and for Antigravity and Grok Build, which count a turn only at
    its end, how full the context is shows meanwhile. The turn's end then says what it used for good, the
    requests no message showed among it. Under a context of 100,000 tokens or more, a
    line says how long the provider still keeps it cached (*Cached for 38 more min*, then *No longer
    cached*), with *Compact* beside it: a message sent in time reads the conversation at about a tenth of
    the usage, a later one counts all of it once, and compacting before that is cheap. It is a line to
    glance at, never a question. Known for Claude accounts and Anthropic's API. Rest the mouse on the context to see what it
    holds: the system prompt, the tools (the app's or Claude Code's, and those of MCP servers), the
    skills, memory files, the messages and the free space. A Claude account reports this after each turn
    (`get_context_usage`, as `/context` shows it, which uses nothing); for an API provider the app sizes
    each part of its request and gives the conversation the rest of the tokens the provider counted. The
    session keeps the latest breakdown.
  - Each number opens into a card when the mouse rests on it, drawn in greys by size. *Context*: a
    ring of the whole window with how full it is in its middle, what is in use and what room is left
    beside it, and each part with what it is made of (the memory files by name, the tools by MCP
    server, the skills listed, the messages as tool calls, tool results, replies and yours); what is
    held back for compacting is drawn hollow, at the ring's end. *Tokens* and *From cache*: new
    input, what was written to and read from the cache, and the output. *Tool calls*: a ring by tool,
    with how many failed and how many were a subagent's. *Cost*: by model. The cards are worked out when
    they are looked at, not while the agent works.
  - *Skills*: the skill the conversation loaded last, and how many more it holds. The card names each
    with what it is for, who loaded it (you, with `/<skill>`, or the agent) and how many turns ago; the
    row lights up for a moment when one is loaded. It is read from the conversation itself: Claude
    Code's `Skill` call or a `/<skill>` you sent, an API agent's `skill` tool, and on Codex a `SKILL.md`
    it read. A summary of the conversation or `/clear` lets them go. A loaded skill also shows in the
    conversation as a row of its own, by name.
  - The tasks and subagents (see above), and the plan's limits (see *Plan limits*).
  - What Claude Code runs in the background (a command, a monitor), while it runs; its row shows a stop
    under the mouse. The session's Claude Code process stays up for it (and for a subagent still at
    work, whichever turn started it) when you open another session (the sidebar shows a still dot by the
    session), so it can finish and the agent can answer it. Should the process end anyway (it
    stopped, or the session's next message goes with another account), a line in the conversation says
    which task or subagent was stopped with it, and that subagent's card says it was. What a subagent runs in the background is the subagent's: it shows in
    the subagent, not as lines in your conversation. Nothing of it outlives the app.
  - The git repository of the session's folder: the branch (a click switches it), how far it is from what
    it tracks, and the changed files with their added and removed lines (a click opens the diff). What
    was committed is no change any more, so under the changes (*Everything is committed*, once nothing
    is left) the commits that wait to be pushed are listed, the newest first: each with the first line of
    its message and the lines it added and removed, the newest five until *Show all* is clicked. Resting
    the mouse on one shows its message in full, who wrote it, when, and how many files it changed; a click
    opens all it changed as a diff. For a branch that tracks nothing these are the commits no remote has.
    It works with any remote: GitHub, Azure DevOps, or your own server.
    Committing and pushing are the agent's: the panel only shows. It uses your installed `git` and reads
    the repository again when a turn ends and when you come back to the window. A branch on a GitHub pull
    request shows it in its icon (green while open, a draft's dashed, purple once merged, red once closed) and in a
    line under it that opens its page; the title shows under the mouse. That is asked of your installed
    GitHub CLI (`gh`, signed in by you), only for a repository with a remote, at most every 20 seconds
    unless the refresh button or another branch asks; without `gh` the branch just shows as a branch.
- **Spotlight** (Ctrl/Cmd+K, or the magnifier over the agents). One field over everything: it finds
  sessions by title at once and by what was said in them a moment later, agents by name, and things to do
  (a new session, a new agent, the statistics, the settings, the side panel). Arrows move, Enter opens,
  Esc closes. A session found by what was said in it opens at that place, with the words washed and the
  find bar open on them.
- **Statistics** (the chart at the foot of the sidebar). Tokens, cost, sessions, tool calls, cache hits,
  active days, streaks and the busiest day, over the last 7, 30 or 90 days, a year or all time; a year of
  days as a grid that is brighter the more was used (by tokens, cost or tool calls); the period day by
  day; where the tokens went (output, new input, written to and read from the cache); what each provider,
  model, agent and tool used (a provider since removed under the name and mark it had: logged after
  version 0.1.18 as it was; before, as the models it answered with tell, a Claude model an account's and, where
  the app's own tools were called, the API's); and where each account's plan limits stand (kept between runs; opening the
  statistics asks each signed-in account, as the side panel does). They are counted from a
  usage log of their own, so deleting a session does not lose what it used. Tokens are counted by
  request: a turn of an account counts every step it took and what its subagents used, each under the
  model that used it (Claude Code's own count of the session, of which a turn is what was added; Codex's
  as it says each request; Antigravity's as it says each prompt, and Grok's where it says any). Turns logged up to version 0.1.15 were
  counted by the size of the conversation at their end alone, so the days before read lower than they
  were; their cost was always the whole turn's.

### Speaking instead of typing

Off until you ask for it. Nothing of it is downloaded, loaded or listening before you choose a speech model
in Settings, Voice; from then on a microphone stands under the message box, and the keys you choose dictate
into any program.

- **It hears on this computer.** A speech model runs on your graphics card (Vulkan on Windows and Linux,
  Metal on macOS) or, where there is none, on the processor. The sound of your voice never leaves the
  computer, and the microphone is open only while you speak. The model is loaded when you first speak
  (the very first time on a graphics card that takes up to half a minute, after that a second or two) and
  put away after ten minutes without use, or as long as you say.
- **Models.** *Choose* on the Voice page lists those that hear the language you speak: the three that suit
  it best side by side, each with how long you wait once you stop, how many words of a hundred it gets
  wrong, what it hears and whether it takes your own words; then the others. What is on this computer
  already always shows. A model is a click to download (its size is on the button; a download can be
  paused, and goes on where it stopped), to use and to delete. A download becomes a model only when it has
  the size and the SHA-256 the app knows for it. The models are kept in `~/.atroxabot/speech/` or in the
  folder you choose on the page, and move along when you choose another.
- **In the message box.** Click the microphone and speak: your words show at the caret as they are heard,
  those that may still change fainter. Click the tick when you are done, or hold the microphone down while
  you speak and let go. Enter finishes and sends as soon as it is written; Esc forgets what was said. What
  you say only ever lands in the message box: sending stays yours.
- **In any program.** Choose keys on the Voice page (any chord; on Windows modifier keys alone too). Hold them while
  you speak and let go: the words are typed where your cursor is. A short press keeps listening until you
  press again (a switch), and Esc forgets it. A small bar at the top of the screen (or the bottom) shows
  that you are heard and what was heard so far. Other keys of your choosing type what you said last once
  more. The words are pasted (the clipboard is as it was afterwards, and clipboard histories are told to
  leave them out); with typing off, or where the program in front does not let the app type, they are
  copied and the bar says so. Sounds say when it starts and stops listening.
- **What is written.** "Uh" and words said twice are left out. Your own names and words (*What is
  written*, *Your own words*) are told to the models that take them, and what a model keeps hearing
  instead is replaced. A provider of yours can tidy what was said (*Tidied by*): what was misheard is put
  right and what you took back is left out. It is off by default, sends the words and never the sound, is
  offered for API providers and Claude accounts only, and is never in the way: after six seconds, or when
  what comes back cannot be a cleaned copy of what you said, your words stay as they were heard.
- **Remembered.** What you dictated is kept for a week (or a day, a month, not at all) in
  `~/.atroxabot/speech.json`, and listed on the Voice page to copy again.
- **Linux.** Under X11 it works as above. A Wayland desktop lets no program watch the keys: bind a key of
  your desktop to `atroxabot --dictate toggle` (or `start`, `stop`, `cancel`) instead; the words are typed
  with `wtype` where it is installed and copied otherwise.

### Voice calls

The phone in the top bar calls the agent; it is there once the voice provider that agent speaks through
has a key. It listens until you pause, transcribes, answers, and speaks
sentence by sentence; talk over it and it stops. Speech comes from **Fish Audio** or **ElevenLabs** (add
one in Settings, Voice, and pick a voice per agent). A call is part of the session, so it can be read
back. M mutes, Esc hangs up. Use headphones: there is no echo cancellation.

With a speech model on this computer (see above) a call hears with it rather than through the provider:
your voice stays here and hearing costs nothing, while the agent's voice still comes from the provider.
*Calls hear on this computer* in Settings, Voice turns that off.

### The app

- **Looks.** The app draws its own title bar. The sidebar sits on the window, the session floats beside it
  on a rounded canvas, and the side panel on one of its own; the agent editor, the settings, the
  statistics, the spotlight, a file's diff and a picture open over them. Three themes: Black (the
  default), White and Amber. Zoom with Ctrl/Cmd + and -; the smallest the window goes grows with the zoom
  (up to most of the screen), so the layout fits as it does unzoomed. Scrolling eases and never
  overshoots. Resizing lays out again what is in view at once and the rest of a long conversation over
  the next frames, so it stays smooth.
- **Connections.** What the app sends itself over HTTPS (to a provider's API, an MCP server, a voice
  service, GitHub for skills and updates) agrees on its key with X25519 and ML-KEM-768 together wherever
  the server can, so what is recorded today is not read by a quantum computer later. What an account's
  own tool sends (Claude Code, Codex, Antigravity, Grok Build) is that tool's.
- **Closing the window** keeps the app running by default, so agents and calls go on (Settings, General,
  *When you close the window*; the other choices are to minimise or to quit). On Windows the window goes
  to the tray: a click on the icon by the clock opens it again, and its menu opens it or quits; starting
  AtroxaBot again also brings the window back. On macOS the app hides as with Cmd+H, and its Dock icon
  brings it back. Linux has no tray here, so the window is minimised. Ctrl+Q quits (Cmd+Q on macOS).
- **Notifications** (Settings, Notifications). While you look elsewhere, the system tells you when a reply
  is finished, when an agent asks for approval or asks a question, when a turn fails, and when a usage
  limit stops a session: each kind has its own switch. A notification names the agent and what happened,
  with the session's title and a line of the conversation (the reply's last words, the command that
  waits, the question); *Show what was said* off keeps both out, for a shared screen. *Show them* says
  when: while you are in another app (the default), only while the window is hidden or minimised, or
  always, which leaves out only the session on screen. *Leave out short turns* keeps quick answers
  quiet; a turn you stopped yourself, and one that goes straight on with what you sent meanwhile, is
  never told. *Play a sound* and *Send a test* are there too, and so is whether the taskbar button
  flashes (the Dock icon bounces) for the same news.
  - Windows shows them through the tray icon, so the icon is by the clock while one may still be
    answered: a click on the notification opens the session it is about, and coming back to the window
    takes both away.
  - macOS shows them through `osascript`, so they appear as Script Editor's, and a click cannot lead
    back to the session. Linux uses `notify-send` (libnotify), where a click does nothing either.
- **Keeping the computer awake** (Settings, General, *Power*; off unless you turn it on). While an agent
  works or a call runs, the computer does not go to sleep by itself; the screen may still turn off, and
  you can still put it to sleep yourself. It ends with the last turn, and with the app however it
  ends. Windows is asked directly (`SetThreadExecutionState`); macOS runs `caffeinate`, Linux
  `gnome-session-inhibit` on GNOME and `systemd-inhibit` elsewhere.
- **Streamer mode** (Settings, General, *Privacy*; Ctrl+Shift+H from anywhere, or the spotlight). For
  streaming or sharing your screen. While it is on, the sidebar's foot says so, and a click there ends it.
  - Wherever the app shows text (replies, code, diffs, tool calls, tooltips, the message box), six dots stand
    for email addresses, keys and tokens of well-known services, values given to names like `API_KEY` or
    `"password"`, private keys, a user and password in an address, the user's name in the path of a home
    folder, and public IP addresses (not `127.0.0.1` or your own network's).
  - Other sessions' names, the folders you worked in lately and the list of worktrees are bars until the mouse
    is on them; the session you have open keeps its name. An agent shows what it is for, not what it said last.
  - An account shows its plan only ("Signed in · Claude Max"), a commit's card not who wrote it, and the
    system's notifications quote nothing.
  - Only what is drawn changes: copying gives the real text, and agents read and write as before.
  - What it cannot know stays: a person's name in a sentence, a password that nothing calls one, what is in a
    picture, agents' names, and other windows, such as the terminal an account signs in through. Text being
    written can show the start of an address or a key for a moment, before it can be told for one.

## Keyboard shortcuts

Ctrl on Windows and Linux, Cmd on macOS.

| Keys | Does |
|---|---|
| Ctrl+N | New session |
| Ctrl+Shift+N | New agent |
| Ctrl+K | Spotlight |
| Ctrl+F | Find in the session (Enter / Shift+Enter: next / previous) |
| Alt+← / Alt+→ (macOS: Cmd+[ / Cmd+]), or the mouse's back and forward buttons | The session you looked at before / the one you came back from. With a menu or a window open, back closes it |
| Page Up / Page Down | Move the conversation (or an open diff, or the statistics) by a page |
| Ctrl+Home / Ctrl+End | Its start / its end; at the end it follows the newest message again |
| Ctrl+Z / Ctrl+Y (or Ctrl+Shift+Z) in any text field | Undo / redo what was typed, a word at a time |
| ↑ / ↓ in an empty message box | Earlier messages you sent |
| Enter | Send (while the agent works: put in line for its next step) |
| Ctrl+Enter | *Send now*: stop the step in progress and send what waits |
| Esc | Stop the turn; close a menu, list, card, picture or diagram |
| + / - / 0 on a diagram opened large | Zoom in / out / fit |
| Tab | Take the suggested next message |
| `@` / `/` | List the folder's files / the commands and skills |
| Ctrl+V | Paste a picture or copied files |
| Enter / Esc on an approval | Allow / deny (with what is written in the message box as the reason) |
| 1, 2, 3 … on a question | Pick that option |
| Ctrl + / Ctrl - | Zoom |
| Ctrl+Shift+H | Streamer mode on / off, whatever is open |
| Enter / Esc while you speak to the message box | Finish and send / forget what was said |
| The keys you chose in Settings, Voice | In any program: hold to dictate there, a short press to keep listening; Esc forgets it |
| M / Esc on a call | Mute / hang up |
| Ctrl+Q | Quit |

## Claude accounts and Anthropic's terms

Claude accounts exist to be used within Anthropic's terms for Claude Code and the Agent SDK, and the code
is written to keep them there:

- AtroxaBot **starts the Claude Code binary you installed, as published**. It does not bundle, modify,
  patch or wrap it.
- **Installing** is Anthropic's own installer, as its setup page gives it (`irm https://claude.ai/install.ps1 | iex`
  on Windows, `curl -fsSL https://claude.ai/install.sh | bash` elsewhere), started by *Install* in a
  terminal you see. The app never downloads, unpacks or places Claude Code itself. **Updating** is Claude
  Code's own `claude update`, which Anthropic's setup page gives for not waiting until it updates itself,
  started by *Update* the same way.
- AtroxaBot **never handles your sign-in**. It offers no Claude sign-in of its own and never reads, stores
  or forwards Claude credentials or tokens. *Sign in* opens Claude Code's own `claude auth login` in a
  terminal, which signs you in through Anthropic's flow. Usage is billed to the account you sign in to,
  under your own agreement with Anthropic.
- **Several accounts** use the mechanism Anthropic documents for exactly that: each extra account is a
  Claude Code configuration folder of its own (`CLAUDE_CONFIG_DIR`, under `~/.atroxabot/claude/<id>/`),
  with its own sign-in, settings and history. The first account, "Claude", is the Claude Code setup you
  already have. An added account starts without your skills, plugins and settings (install them in it by
  running `claude` with its `CLAUDE_CONFIG_DIR`); the skills in Settings, Skills reach every account
  without that. If you would rather have every account explicit, take "Claude" off the list in Settings;
  *Add account* puts it back. AtroxaBot only tells Claude Code which folder to use; what is in it is Claude
  Code's.
- The account's email and plan shown in Settings, the model list, the commands and skills, and the plan's
  usage limits are what Claude Code itself reports.
- **The plan's limits** are asked of Claude Code with the request the official Agent SDK sends for its
  `/usage` (`get_usage`, the SDK's `usage_EXPERIMENTAL_MAY_CHANGE_DO_NOT_RELY_ON_THIS_API_YET`): Claude
  Code fetches them from Anthropic with its own sign-in, no model is called, and AtroxaBot never sees a
  token. The scan of local transcripts that `/usage` also shows is skipped. A check starts Claude Code for
  that account in a folder of no project and without MCP servers, and stops it once it has answered
  (about two seconds; checks of several accounts take turns, and Claude Code answers from what it fetched
  in the last minute). AtroxaBot never calls Anthropic's usage address itself.
- **The skill library** reaches Claude Code through its documented `--plugin-dir` flag, which loads a
  plugin for that session only: nothing is installed into, or read from, an account's folder.
- **The suggested next message** is Claude Code's own `--prompt-suggestions` flag (the Agent SDK's
  `promptSuggestions` option): Claude Code makes the guess and sends it after the turn; AtroxaBot only
  shows it.
- Besides `CLAUDE_CONFIG_DIR`, AtroxaBot sets what the official Agent SDK sets so that Claude Code reports
  when it runs a turn (`CLAUDE_CODE_SDK_READS_SESSION_STATE`). It does not set the variables that would say
  it is Anthropic's SDK (`CLAUDE_CODE_ENTRYPOINT`, `CLAUDE_AGENT_SDK_VERSION`): Claude Code labels its own
  process (`sdk-cli`). Started from inside a Claude Code session (as a developer does), the app passes
  nothing of that session on: not its label, its session id, its way back in or its account folder, so
  the app's sessions are never taken for part of it.
- An agent on a Claude account runs with **the agent's own system prompt**, not Claude Code's: who it is,
  your instructions, and a short section on how to work (act rather than describe, read before changing,
  check its work, be careful with what cannot be undone, ask with questions, delegate to subagents, use
  skills). Claude Code's prompt is written for its terminal and its own name; what an agent still needs
  from it is restated, the rest left out. Claude Code still adds your `CLAUDE.md` files, the list of
  skills and subagents, and the environment (date, system, folder) to the conversation by itself.
- AtroxaBot does not pay for, resell or intermediate Claude usage, and is not Claude Code: it is not built
  or endorsed by Anthropic.

If you distribute AtroxaBot to others, read Anthropic's
[legal and compliance page](https://code.claude.com/docs/en/legal-and-compliance), its
[authentication page](https://code.claude.com/docs/en/authentication) and the
[Agent SDK overview](https://code.claude.com/docs/en/agent-sdk/overview) yourself: offering Claude Code
inside a product has conditions (the Commercial Terms, among them), and they can change.

The `crates/claude-agent` crate is the port of the Agent SDK's transport: one process per open session,
newline-delimited JSON on its standard input and output, permission prompts answered from the app. Every
message is sent as typed by a person (`origin`), and `--replay-user-messages` has Claude Code say when a
message sent during a turn is taken in (under the `uuid` it was sent with). How such a message is read
(after the running tool calls, or as a turn of its own right after; `queued_turn_count` in the result says
so), how an interrupt keeps or drops it (`cancel_queued`) and how `/clear` resets the context were checked
against Claude Code 2.1.322, as was the shape of its answer to `get_usage` (rerun
`cargo test -p atroxabot-claude-agent live_plan_usage -- --ignored` after Claude Code changes: it uses
nothing).

As the official SDK does for a host that offers them, `initialize` tells Claude Code that the app stops
tasks one at a time (`perTaskStopAffordance`: an interrupt then ends only the turn, and `stop_task` stops a
subagent or a command) and wants what subagents write and think (`forwardSubagentText`, which only passes
on what Claude Code already has; nothing more is asked of the model). Which subagents and commands run in
the background is Claude Code's own list (`background_tasks_changed`, the level the SDK tells hosts to
prefer over pairing starts and ends, so that a missed end leaves nothing shown as running); before a
binary has sent it, and on binaries that never do, each task's start and end say it. A subagent taken up
again keeps its `task_id`, by which its news and messages go to the call that first started it. An MCP server's `elicitation` is
answered from the cards above. The app also follows what Claude Code reports by itself: a model that
declined a request and the one that answered instead (`model_refusal_fallback`; when the session goes on
with it, so does the session's model, and a line in the conversation says so), a request declined with no
fallback, a call it turned down (`permission_denied`), the slash commands and skills of the session's own
process (its folder's included, `commands_changed` when they change), and transcript lines it could not
save for a full disk (`session_writes_lost`, told once). These were written from the SDK's types (0.3.325)
and Claude Code 2.1.322 knows each of them; none was run against a live account.

## Codex accounts

A Codex account is the Codex CLI you installed, used the way OpenAI documents for clients of its own:

- AtroxaBot **starts the Codex binary you installed, as published** (`codex app-server`, "the interface
  Codex uses to power rich clients", over its standard input and output), found on your `PATH` or in the
  usual install folders (OpenAI's installer's among them). An npm install's `codex.cmd` shim is never run:
  the native binary beside it is.
- **Installing** is OpenAI's own installer (`irm https://chatgpt.com/codex/install.ps1 | iex` on Windows,
  `curl -fsSL https://chatgpt.com/codex/install.sh | sh` elsewhere), started by *Install* in a terminal
  you see. No account's `CODEX_HOME` goes with it, and the app never downloads or places Codex itself.
  **Updating** is Codex's own `codex update`, started by *Update* the same way; whether it can put a newer
  release in place depends on how Codex was installed, which it says there.
- AtroxaBot **never handles your sign-in**. *Sign in* opens Codex's own `codex login` in a terminal; the
  app never asks the app server to sign in, never reads or stores Codex's credentials, and refuses when
  Codex asks a client for tokens. Usage is billed to the account you sign in to.
- **Several accounts**: the first is whoever `codex` is signed in as in your terminal, with its settings
  (`~/.codex`). Each account you add is a Codex home of its own (`CODEX_HOME`, under
  `~/.atroxabot/codex/<id>/`), with its own sign-in, settings and conversations. AtroxaBot only tells
  Codex which folder to use.
- A session is a Codex thread, resumed by its id; the agent's instructions go in as the thread's developer
  instructions, on top of Codex's own; your `AGENTS.md` files are Codex's to read. The app's MCP servers
  and the skill library are given to Codex for the run (`-c mcp_servers.…`, `skills/extraRoots/set`):
  nothing is written to an account's own configuration.
- **Approvals.** Who answers what Codex asks is said when the conversation opens (`approvalsReviewer`):
  you, or at *Auto* Codex's own review (`auto_review`), in which another model weighs what the agent wants
  against what you asked for. That takes a few seconds each time and uses the account a little more. *Auto*
  has no sandbox: in one, every commit and every download fails first and is then reviewed. Without one
  Codex asks only about the commands it takes for dangerous. Where Codex does not know the review, or your organisation does
  not allow it, you are asked.
- **The sandbox on Windows.** Codex has none there until its configuration names one, and without one it
  quietly works read-only, so that every edit and every command is asked about. When the account's
  configuration names none (`windowsSandbox/readiness`), AtroxaBot names one for the session: Windows' own
  (`mxc`), which needs no administrator and changes nothing on disk, or where Windows or Codex is too old for
  it `unelevated`, which adds an entry to the permissions of the folders the agent may write in. A sandbox
  you chose in Codex's configuration is left as it is, and nothing is written there.
- A message sent while Codex works is put into the running turn (`turn/steer`), where it reads it at its
  next step; one it does not take in is sent again as the next message. *Send now* stops the turn and
  sends it right after.

OpenAI's page on the app server says to contact OpenAI before shipping an integration for enterprise use,
and (as we read it) that signing users in through the app server is not for commercial or hosted services;
AtroxaBot does not sign anyone in. Read [OpenAI's page](https://developers.openai.com/codex/app-server)
yourself before distributing the app.

`crates/codex` is the transport. What it sends and reads was checked against Codex CLI 0.167.1 **signed
out** (the handshake, models, threads, resuming, a turn that fails for want of a sign-in, steering,
interrupting, compaction). Replies, commands, approvals, the review letting things through, usage and limits
were run against a signed-in account with 0.178.0 on Windows
(`cargo test -p atroxabot-core live_codex_asks_little -- --ignored`, which spends a little of it). A review
that refuses, questions, plans and sub-agents are written from Codex's own protocol types and were not.
A command a turn leaves running in the background reports its end after the turn has ended (seen with
0.178.0: a build that outlived a turn the usage limit stopped, and one that ended 17 seconds after the user
stopped its turn). Its result goes to the call in the reply that made it, whenever it comes: between turns it
starts nothing, and during a later turn it is no call of that turn's. Stop with no turn running at Codex ends
the turn in the app at once.

## Antigravity accounts

An Antigravity account is the Antigravity CLI (`agy`) you installed, driven the way an editor drives it.
What an app may do with it is Google's to say, and Google's rules are not Anthropic's or OpenAI's:
[What Google's terms allow](#what-googles-terms-allow) below says what they are, where they are written,
and what the app does and leaves alone because of them. **Read it before you connect a Google account:
the terms name suspension of the account as what a breach costs.**

- AtroxaBot **starts the Antigravity binary you installed, as published** (`agy acp`, which speaks the
  Agent Client Protocol over its standard input and output), found on your `PATH` or where Google's
  installer puts it (`%LOCALAPPDATA%\agy\bin` on Windows, `~/.local/bin` elsewhere). Only the native
  binary is run, never a `.cmd` launcher. It tells Antigravity it is AtroxaBot, nothing else. Google
  offers other makers' models only to the editors it lists (JetBrains' IDEs, Android Studio, Zed, Xcode);
  the app does not say it is one of them, so it is offered what any client is: the Gemini models.
- **Installing** is Google's own installer (`irm https://antigravity.google/cli/install.ps1 | iex` on
  Windows, `curl -fsSL https://antigravity.google/cli/install.sh | bash` elsewhere), started by *Install*
  in a terminal you see. The app never downloads or places Antigravity itself, and offers no update for
  it: Google documents no command that updates it.
- **Signing in** is Antigravity's own. *Sign in* opens its `agy acp --login` in a terminal. A session
  that Antigravity tells it needs a sign-in asks it to use the one it has (the protocol's `authenticate`,
  with `oauth-personal`, which is what Google's page on `agy acp` has a client do): signed in, nothing
  more happens; not signed in, Antigravity opens Google's sign-in in your browser and the session goes
  on once you are through with it, or the session says that you are not signed in. The check in
  Settings asks that only of an account you added, which cannot open a browser; your first account is
  never asked there, so that looking at the settings opens no page you did not ask for. The sign-in
  itself never leaves Antigravity: the app never reads, copies, stores or sends it.
- **No plan limits.** Antigravity tells a client none. Other apps show them by taking the sign-in out of
  Antigravity's files and asking Google with it, which Google's terms forbid, so the app does not. What
  Google allows is asking Antigravity's own `/usage` when you look, never on a timer; the app does not
  do that yet.
- **Several accounts**: the first is whoever `agy` is signed in as in your terminal, with its settings
  (`~/.gemini`). Each account you add is a folder of its own (`--gemini-dir`, under
  `~/.atroxabot/antigravity/<id>/`), with its own sign-in, settings and conversations. Antigravity keeps
  the Google sign-in of every folder in one entry of the system's keyring, and keeps it in the folder
  only when it takes itself to be reached over SSH, so an added account is started with `SSH_CONNECTION`
  set. Google documents no way to keep two accounts apart: this one may stop working with a later
  Antigravity. The first account is started plainly. Which account a session uses is yours to choose:
  the app never changes it by itself.
- **What the app touches in an account's folder** is two things, and nothing of a sign-in. An account
  you added gets copies of your own instructions for every Antigravity (`AGENTS.md` and `GEMINI.md` from
  your `~/.gemini`), where Antigravity looks for that account's; they are brought up to date each time a
  session starts, and one you wrote or changed in the account's folder is yours and stays as it is
  (`.atroxabot-rules.json` there says which are copies). And the empty conversation that asking what an
  account offers leaves behind is removed again, by its id, in your first account too. Nothing else in
  an account's folder is read or written.
- A session is an Antigravity session, resumed by its id. When Antigravity no longer has the
  conversation, the one started in its place is told what was said so far, with your next message. The
  agent's instructions are added to Antigravity's own system prompt where it takes them. The app's MCP
  servers are given to Antigravity for the run (one reached over HTTP has it started with
  `--process-per-session`, as Google's page says it must be); the skill library is not (Antigravity has
  no way to be shown one for a run).
- **Approvals.** Antigravity asks about what it does, and the agent's autonomy answers what it settles
  (see *Autonomy*); what is left is asked on the approval card. An agent on *Auto* has its session put
  in Antigravity's own `auto` mode where that is offered; every other level keeps it in `default`.
- A message sent while Antigravity works is put into the running turn, where it reads it at its next
  step; one it does not take in is sent again as the next message. *Send now* puts it in at once and
  stops nothing: Antigravity takes it up right away, and the commands and agents the turn started go on.
- **What it leaves running.** A command that outlives its turn (a build, a test run) is listed in the
  side panel under *In the background* until Antigravity says it ended; the session's process is kept
  for it, and Antigravity goes on by itself when it is done. Between turns its stop icon there ends what
  runs, all of it at once (Antigravity has no way to end one alone). A command started to stay (a
  server) is not waited for.
- **Its tools by their names.** A tool of an MCP server shows as that server's tool, also when
  Antigravity reaches it through its own `call_mcp_tool`; a web search shows as one; another agent it
  starts shows what it is there for and what it was asked.
- **It starts slowly.** Antigravity unpacks itself every time it starts, about a gigabyte, which can
  take a minute: a session's first message says so while it waits, and the session's process is kept a
  while after you look elsewhere, as every account's is. It unpacks into a folder of the app's
  (`cache/antigravity/`, one folder per process), which is removed when the process has ended: a process
  that had to be ended cannot clean up after itself, and would leave that gigabyte in your temporary
  folder each time. What an earlier run left there is removed at the next start.
- **What an account offers** (its models and their levels) is asked once and kept in
  `antigravity.json`, so opening the app starts nothing. Every session that opens brings the list up to
  date (after Antigravity updated itself, say), and the refresh icon on the account's row in Settings,
  Providers asks anew.
- **When an account's quota is used up** Antigravity refuses the turn, and the session stops there and
  says so, whatever *When an account runs out* is set to. It neither tries again later nor moves to
  another account by itself: Google's terms want a person to send every message and forbid changing
  accounts automatically. You send it on, or move it to another provider, yourself.

### What Google's terms allow

Read on 2026-11-20; they change, so read them again before you rely on this. Nobody at Google has
looked at AtroxaBot or approved it.

**What is written.**

- [Antigravity's Additional Terms](https://antigravity.google/terms), section 6, forbid "using the
  Service in connection with products not provided by us", and say: "Using third party software, tools,
  or services to access the Service (e.g. using OpenClaw with Antigravity OAuth) is a breach of this
  Agreement", for which an Antigravity or Gemini CLI account may be suspended or ended. The terms do not
  mention `agy acp`, editors or the Agent Client Protocol.
- [Antigravity's FAQ](https://antigravity.google/docs/faq) says the same of other coding agents used
  with an Antigravity login, says that wrapping `agy` inside another coding agent or app and switching
  accounts automatically are not supported on consumer plans, and names an API key (Google AI Studio or
  Gemini Enterprise) as the way to use Gemini from another maker's agent.
- Google's page on [`agy acp`](https://antigravity.google/docs/ide/extensions/acp/) says "Any ACP client
  can launch Antigravity CLI", that it uses the sign-in you made with `agy` or `agy acp --login`, and
  that without one "the client can ask you to sign in" with `oauth-personal` (a Google account in the
  browser), a Gemini API key (`GEMINI_API_KEY`) and others. It lists the flags the app passes, and the
  editors that are offered other makers' models. See also
  [the CLI's page](https://antigravity.google/docs/cli/acp/).

**How these have been explained.** Read to the letter, section 6 forbids every app that is not
Google's; the page on `agy acp` invites any client. People answering for the project on
[its issue tracker](https://github.com/google-antigravity/antigravity-cli/issues/1493) and on
[Google's developer forum](https://discuss.ai.google.dev/t/personal-app-using-the-official-agy-acp-binary-with-google-ai-pro-permitted/198889)
([more](https://discuss.ai.google.dev/t/is-a-desktop-app-that-runs-the-official-agy-acp-for-several-supervised-coding-tasks-allowed-on-a-personal-plan/199703),
[more](https://discuss.ai.google.dev/t/an-acp-service-compliance-question/200200),
[more](https://discuss.ai.google.dev/t/is-a-desktop-plugin-allowed-to-launch-the-official-agy-acp-server-with-the-users-own-google-sign-in/200702))
drew the line in October and November 2026 as below. Those answers are not part of the terms, the
pages do not show who their authors work for, and an older answer was contradicted by later ones.

The two that say most are about another app, T3 Code
([the first](https://discuss.ai.google.dev/t/tos-clarification-is-t3-code-official-antigravity-acp-agent-permitted-under-the-antigravity-terms-of-service/192027),
[the second](https://discuss.ai.google.dev/t/conflicting-guidance-on-using-t3-code-with-personal-google-ai-subscriptions/197131)).
They call it permitted for one person's own interactive work, and give the reason as how it is built,
not who built it: it talks to Google's unmodified ACP agent over the protocol, and that agent signs in
by itself, "rather than scraping credentials or driving the desktop app externally". That is how
AtroxaBot is built too. They name the agent as the ACP Registry's `antigravity-acp`; a later answer
says an installed `agy acp` stands the same. They add that such a client is offered only the Gemini
models of your plan, that posts on social media are not policy, and that a breach costs the Antigravity
and Gemini CLI access, not the whole Google account. Whether this holds for every client built this
way, or only for those named, was asked there twice and not answered.

| | Said to be | AtroxaBot |
| --- | --- | --- |
| One person's own app starting the unmodified `agy acp` and talking to it, with that person driving each session | Allowed; no approval or listing needed | This is what it does |
| The sign-in: `agy acp --login`, or the client asking for `oauth-personal` | Allowed | Both, see *Signing in* above |
| Reading Antigravity's stored sign-in, or using it outside the binary (how other apps read plan limits) | Forbidden | Never |
| Asking Antigravity's own `/usage` | Allowed when the user looks, not on a timer | Not done yet |
| Several sessions at once, each started by the user | Allowed; they share one quota | Yes |
| Messages nobody sent: a session that goes on by itself, a loop, something that runs unattended | Forbidden with a Google account sign-in | An Antigravity session never goes on by itself, see *When an account's quota is used up* |
| Changing accounts automatically | Forbidden | Never: you choose the account |
| Antigravity as the engine behind another coding agent | Forbidden | Nothing in the app does this |
| An agent that works without asking each time (auto mode, permission rules) | Allowed in a session of your own | The agent's autonomy, see *Approvals* |
| A commercial plugin for another kind of program that downloads `agy` and uses it as its engine | Forbidden, also with the binary unmodified | The app is free and open source, installs nothing itself, and is for the same work `agy` is: but it is not a code editor, which is what `agy acp` was said to be for |
| Instructions of the app's added to Antigravity's system prompt | Asked, not answered | The agent's own instructions are added |
| Saying the client is another one, to be offered more models | Not asked | Never: it says AtroxaBot |
| Keeping two accounts apart with `SSH_CONNECTION` | Not documented, not asked | Done for accounts you add |

**What that leaves.** The app is built to stay on the allowed side of that line, and the rows that
nobody answered are real doubts. Using a Google account through AtroxaBot is your own decision and at
your own risk. The way Google names for apps that are not its own carries none: add Gemini as an API
provider, with a key from Google AI Studio.

`crates/antigravity` is the transport. It is written from the Agent Client Protocol, from Google's pages
above and from how other clients drive `agy acp`, and **has not been run against the real binary yet**:
expect rough edges.

## Grok Build accounts

A Grok Build account is the Grok Build CLI (`grok`) you installed, driven the way an editor drives it. Grok
Build is SpaceXAI's coding agent: since 30 November 2026 it is also what Cursor became, its terminal
program the companion of the Grok Build desktop app. What an app may do with a Grok account is xAI's to
say: [What xAI's terms allow](#what-xais-terms-allow) below says what was found, and what was not. **Read it
before you connect an account.**

- AtroxaBot **starts the Grok Build binary you installed, as published** (`grok agent stdio`, which speaks
  the Agent Client Protocol over its standard input and output), found on your `PATH` or where xAI's
  installer puts it (`~/.grok/bin`). Only the native binary is run, never a `.cmd` launcher. It tells Grok
  it is AtroxaBot.
- **Installing** is xAI's own installer (`irm https://x.ai/cli/install.ps1 | iex` on Windows,
  `curl -fsSL https://x.ai/cli/install.sh | bash` elsewhere), and **updating** its own `grok update`, each
  started by its button in a terminal you see. The app never downloads or places Grok itself. (Grok may
  also update itself, as its settings say; that is Grok's own doing.)
- **Signing in** is Grok's own. *Sign in* opens `grok login` in a terminal, which shows xAI's sign-in in
  your browser. A session that Grok tells it needs a sign-in asks it to use the one it keeps (the
  protocol's `authenticate` with `cached_token`, as xAI's page on headless use has a client do), and never
  to open a browser for one: not signed in, the session says so. The sign-in itself never leaves Grok: the
  app never reads, copies, stores or sends it, and never looks inside Grok's folder.
- **No plan limits.** Grok tells a client none over the protocol. Other apps show them by taking the
  sign-in out of Grok's `auth.json` and asking xAI with it, which the app does not do.
- **Several accounts**: the first is whoever `grok` is signed in as in your terminal, with its settings
  (`~/.grok`). Each account you add is a folder of its own (`GROK_HOME`, under `~/.atroxabot/grok/<id>/`),
  with its own sign-in, settings and sessions. xAI documents `GROK_HOME` as the folder Grok keeps all of
  that in, but not as a way to keep two accounts apart. Which account a session uses is yours to choose:
  the app never changes it by itself.
- **Models.** What an account offers is what `grok models` lists, which opens no session, so asking costs
  nothing and is done whenever the account's row is looked at anew. The levels a model thinks at are said
  by Grok when a session opens, kept in `grok.json`, and offered from then on; Grok takes the level with
  the model.
- A session is a Grok session, resumed by its id where Grok can resume it. Where it could only load it
  (Grok's own clients have found it may never answer then), or no longer has it, the one started in its
  place is told what was said so far, with your next message. The agent's instructions are given to Grok
  as rules on top of its own system prompt. The app's MCP servers are given to it for the run; the skill
  library is not.
- **Approvals and questions.** Grok asks about what it does, and the agent's autonomy answers what it
  settles (see *Autonomy*); what is left is asked on the approval card. Its questions come to the question
  card, several at once if it asks several; an answer of your own words goes to it as a note. A plan it
  wants to show is shown in the conversation, and it is told to wait for what you make of it.
- A message sent while Grok works is put into the running turn (its `_x.ai/interject`), where it reads it
  at its next step; one it does not take in is sent again as the next message. *Send now* stops nothing.
- **When an account's usage is used up** Grok refuses the turn, and the session stops there and says so,
  whatever *When an account runs out* is set to: it neither goes on later nor moves to another account by
  itself. You send it on, or move it to another provider, yourself.

### What xAI's terms allow

Read on 2026-12-02; they change, so read them again before you rely on this. Nobody at xAI has looked at
AtroxaBot or approved it.

**What is written.**

- xAI's own announcement of [Grok Build](https://grok.com/news/grok-build-cli) (25 May 2026) says it
  "provides full ACP support to build your own bots and agent orchestration apps".
  [Its documentation](https://docs.grok.com/build/cli/headless-scripting) describes `grok agent stdio` for
  "IDE or tool integration", lists Zed, Neovim, Emacs and marimo as clients, and has a client find the
  sign-in methods Grok offers and use the one it keeps (`cached_token`), or an xAI API key
  (`XAI_API_KEY`); otherwise "Run `grok login` first".
- The same documentation asks you not to copy `auth.json`, where Grok keeps the sign-in, and names
  `GROK_HOME` as the folder for "config, auth, sessions, skills, plugins, and logs".
- xAI's [consumer terms](https://x.ai/legal/terms-of-service) say "You may not share your account
  credentials or make your account available to anyone else". The app was refused when it read xAI's own
  copy, so the terms were read from a copy kept elsewhere (dated 2026-12-01), and only their sections 1
  to 9: those say nothing of apps that are not xAI's, of automation, or of Grok Build. The
  [acceptable use policy](https://x.ai/legal/acceptable-use-policy) could not be read at all.

**What others did.** T3 Code ran the installed `grok` over the protocol until 30 November 2026, when it
moved to Cursor's SDK (bundled, with a sign-in of its own), which AtroxaBot does not do. People on other
projects' trackers read the consumer terms as forbidding a subscription's sign-in in any client that is not
xAI's; none of them quotes a sentence that says so, and none speaks for xAI.

| | AtroxaBot |
| --- | --- |
| Starting the unmodified `grok agent stdio`, as xAI documents for editors and "your own bots" | This is what it does |
| The sign-in | Grok's own (`grok login`, `cached_token`); the app never reads or sends it |
| Reading `auth.json`, or asking xAI with Grok's sign-in (how other apps read plan limits) | Never |
| Messages nobody sent, and changing accounts automatically | Never, as for Antigravity: a person drives every session |
| Saying the client is another one | Never: it says AtroxaBot |
| Keeping two accounts apart with `GROK_HOME` | Done for accounts you add; xAI documents the folder, not this use |

**What that leaves.** xAI invites ACP clients and says nothing that names an app like this one, for or
against; the acceptable use policy is unread. Using a Grok account through AtroxaBot is your own decision
and at your own risk. An xAI API key carries none: add xAI as an OpenAI-compatible provider
(`https://api.x.ai/v1`) with a key from the xAI console.

`crates/grok` is the transport, on the protocol of `crates/acp`. It is written from xAI's pages above and
from how T3 Code drove `grok agent stdio`, and **has not been run against the real binary yet**: expect
rough edges, the more so as Grok Build 2.0 came with the merger.

## For developers

### Build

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
`ATROXABOT_SNAPSHOTS=<folder> cargo test -p atroxabot snapshots -- --ignored`.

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
`cargo test --release -p atroxabot costs -- --ignored --nocapture --test-threads=1` (`shell/perf.rs`). What a
save writes is measured by `cargo test --release -p atroxabot-core saving_a_turn_writes_only_the_turn --
--ignored --nocapture`.

### Layout

| Crate | Purpose |
|---|---|
| `crates/cli` (`atroxabot-cli`) | What the three transports below share, whatever their protocol: starting a binary as published, never a `.cmd`/`.bat` (`launch.rs`); writing to a running one, reading its lines and ending it (`process.rs`); the end of its stderr, to say why it stopped (`stderr.rs`). No dependencies. |
| `crates/claude-agent` (`atroxabot-claude-agent`) | Rust port of the Claude Agent SDK's transport and control protocol. Dependencies: `serde_json` and `crates/cli`. |
| `crates/codex` (`atroxabot-codex`) | Drives the installed Codex CLI through `codex app-server`: the handshake, threads and turns as a state machine without I/O (`machine.rs`), its messages (`parse.rs`), the process (`session.rs`), finding the binary (`cli.rs`). Dependencies: `serde_json` and `crates/cli`. |
| `crates/acp` (`atroxabot-acp`) | The Agent Client Protocol with an agent's installed binary, in the accent of each (`Dialect`: Antigravity, Grok Build): the handshake, sessions and turns as a state machine without I/O (`machine.rs`), its messages (`parse.rs`), the process (`session.rs`), finding and starting a binary (`process.rs`). Dependencies: `serde_json` and `crates/cli`. |
| `crates/antigravity` (`atroxabot-antigravity`) | Drives the installed Antigravity CLI through `agy acp`, on `crates/acp`: finding `agy`, its command line and its account folders (`cli.rs`). |
| `crates/grok` (`atroxabot-grok`) | Drives the installed Grok Build CLI through `grok agent stdio`, on `crates/acp`: finding `grok`, its command line, its account folders (`GROK_HOME`) and what `grok models` says. |
| `crates/mcp` (`atroxabot-mcp`) | A small MCP client (stdio and Streamable HTTP): lists a server's tools and calls them. |
| `crates/core` (`atroxabot-core`) | Agents, sessions and their storage; the API client (Anthropic's Messages in `messages.rs`, OpenAI's Responses in `openai.rs`, Chat Completions in `completions.rs`); the agent loop and its tools (`engine.rs`, `tools.rs`, and `pattern.rs`, the regular expressions `search` reads); the Claude Agent and Codex engines (`claude.rs`, `codex.rs`), and the engine of the agents of the protocol (`acp.rs`) with what is Antigravity's and Grok's own (`antigravity.rs`, `grok.rs`), and an MCP server's form as questions on the app's card (`elicit.rs`); usage statistics (`stats.rs`); git through the `git` CLI (`git.rs`); the sessions' worktrees and their cleaning up (`worktree.rs`); an agent's notes, its own and each project's (`notes.rs`); pictures read and made small enough for a model (`picture.rs`); updating the app from a signed release (`update.rs`); the skill library and its repositories (`skills/`: `fetch.rs` gets a repository, `archive.rs` unpacks GitHub's `.tar.gz`, `scan.rs` reads what it offers, `loaded.rs` which skills a conversation holds). No GUI. |
| `crates/diagram` (`atroxabot-diagram`) | Diagrams from Mermaid's text, without a GUI and without dependencies: `lib.rs` finds the kind and hands the lines to its reader; one module per kind (`flowchart.rs`, `sequence.rs`, `state.rs`, `class.rs`, `entity.rs`, `gantt.rs`, `timeline.rs`, `journey.rs`, `mindmap.rs`, `pie.rs`, `xychart.rs`, `quadrant.rs`, `gitgraph.rs`) reads its syntax leniently and lays itself out into a `Scene` (`scene.rs`: boxes, convex shapes, lines, slices of a ring and words, painted by role, never by colour); `graph.rs` lays out boxes joined by lines in layers (cycles, groups, ports, routes); `look.rs` is the look they share, `note.rs` the notes that stand beside a state or a class, `rows.rs` the rows a timeline and a journey go on over; `text.rs` is what their syntaxes share. `samples/` holds a corpus of diagrams, which the tests read whole and cut off anywhere. |
| `crates/voice` (`atroxabot-voice`) | Hearing on this computer (`hear/`: the engine in a process of its own, which is the app started with `--hear`, so that a model that fails takes nothing with it; `dictation.rs`: the microphone to words, as they are said), short sounds (`cue.rs`); Fish Audio and ElevenLabs speech-to-text and text-to-speech, voice-activity detection, the call loop, and audio devices (`cpal`). |
| `crates/desktop` | The app (`atroxabot`): winit window, wgpu renderer, text engine, immediate-mode UI. |

Every engine reports a turn as the same `AgentEvent`s (`core/src/engine.rs`), and `Session::apply` turns
those into the saved transcript, so the app shows a Claude session, a Codex session, an Antigravity or Grok
session and an API session the same way.

`crates/desktop/src`:

- `gpu.rs` + `shader.wgsl`: one instanced pipeline, one draw call per frame.
- `text.rs`, `font.rs`, `raster.rs`: text. `markdown.rs` → `doc.rs`: laid-out Markdown.
- `diagram.rs`: a diagram's `Scene` made ready for the painter once (`Picture`) and drawn in the
  theme's greys and its eight colours for parts (`Palette::chart`), as lines with round ends and convex
  shapes: two quad kinds of the one pipeline. Lines are never thinner than at the diagram's own size,
  however small it is shown.
- `veil.rs`: what streamer mode hides in a text; `text.rs` lays it out as dots.
- `paint.rs`, `ui.rs`: drawing and widgets. `tip.rs`: what shows when the mouse rests on something, a
  line or a card with a figure (a bar or a ring). `orb.rs`: the agents' faces.
- `logo.rs`: the app's own mark (three bodies in a line) and the platforms' marks, from the outlines in
  `assets/logos/`.
- `tray.rs`: what closing the window does, and the Windows tray icon, through Win32 directly: it is
  also what Windows shows a notification through. `notice.rs`: what a notification says and when one
  is worth showing; `platform.rs` hands it to macOS and Linux, and keeps the computer awake.
- `shell/`: the screen. `sidebar.rs`, `thread.rs`, `change.rs` (an edit call as the lines of a diff),
  `find.rs` (finding text in the conversation), `composer.rs`, `queue.rs`, `limits.rs` (what a session
  does when its account runs out), `plan.rs` (when an account is asked where its limits stand), `warm.rs`
  (how long an account's process outlives the look at its session),
  `question.rs`, `menu.rs`, `panel.rs`, `picture.rs`, `spotlight.rs`,
  `stats.rs`, `agent_form.rs`, `settings.rs`, `skills.rs`, `worktrees.rs`, `update.rs` (the app's version
  and its update button), `call.rs`, `widgets.rs`.
- `speech.rs`: what speaking needs done off the drawing thread: the process that hears, the downloads,
  the tidying, the paste. `elsewhere/`: dictating in other programs, per system (`windows.rs`, `macos.rs`,
  `linux.rs`): the keys that work everywhere (`chord.rs`), the paste, and the window of the bar; `pill.rs`
  draws that bar with the app's own painter, offscreen. `shell/speech.rs` is what happens when the user
  speaks, `shell/voice.rs` the settings' Voice page with the models to choose from.
- `app.rs`: events, threads, engines.

`docs/`: the app's icon and the screenshots this README shows, made from the snapshot scenes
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
it is shaded, and a large surface's shadow is drawn only where it shows (`Painter::shadow_under`). A window that
cannot be seen (minimised, in the tray, or covered where the platform says so) is not drawn at all. A window
without the keyboard is drawn for whoever may be watching it, not working in it (`sight.rs`): at most thirty
times a second while the mouse is elsewhere, and, on Windows, which goes on composing a window that lies
under others and never says so, once a second while the windows above cover all of it (they are measured
four times a second, only while there is something to draw). When the
system asks for less motion (Windows' "Animation effects" off, macOS' "Reduce motion", GNOME's "Enable
animations" off; read at start and whenever the window is focused again), what shows that an agent works holds
still: a steady glow on its face, a still dot, and the window is drawn once a second for the time it has
worked. Model requests, tools, the Claude Agent's process, calls and
file reads run on other threads and post results to the event loop; every file write goes through one
writer thread.

### Storage

Everything lives in `~/.atroxabot/`:

| Path | Holds |
|---|---|
| `config.json` | Providers (with their API keys), voice providers (with theirs), MCP servers, recent folders, the theme, window and zoom, what closing the window does, whether streamer mode is on, whether Claude accounts suggest the next message, whether the side panel is open, the order you dragged the sessions into, when unused worktrees are cleaned up, the repositories worktrees were made in, and what a session does when its account runs out, which notifications are shown and how (only what was changed from the defaults), and whether the computer is kept awake while agents work, and how you speak instead of typing (the model and its folder, the language, the keys, your own words, who tidies what you said, whether calls hear with the model). |
| `agents/<id>.json` | One file per agent. |
| `memory/<id>/notes.md` | An agent's own notes, for every project. Removed with the agent. |
| `memory/<id>/projects/<folder>-<hash>.md` | The agent's notes on one project: the folder's name, and a hash of its path. Removed with the agent's last session in that folder, and with the agent. |
| `sessions/<id>.json` | A session: its folder (and worktree, if any), the provider, model and effort it keeps, for an API session the system prompt it began with, what its account's engine has counted for it by model, whether it is a fork (and, until its first message, where Claude Code is to copy the conversation up to), the provider, model and effort its last message went with, and what was said and done in its latest turn (its replies as they arrived and the pictures its tools showed), with a count of the entries before those. |
| `sessions/<id>.log` | The session's earlier entries, a line of JSON each, as many as its `.json` counts. A session with only one turn has none. |
| `sessions/.index.json` | What the sidebar and an opening session need: titles, each session's provider, model and effort, and the folder it was given (which says whose project notes go with it). |
| `usage.jsonl` | What every reply used (when, which agent and session, the provider its turn ran on with its name and mark then, the model, its tokens, cost and tool calls), a line each; where the requests of a turn were counted by model, a line for each model. The statistics are counted from it; it is started once from the saved sessions and only added to after that. |
| `limits.json` | Each account's plan limits as last reported or checked, with the model a week of its own counts. |
| `models.json` | The models each account offered the last time it said so, with their names and efforts: what a session's model is called until its account answers. |
| `icons/` | Your own pictures of providers (see *Provider marks*). The app only reads it. |
| `speech/` | The speech models you downloaded, a file each (and `<name>.part` while one comes down), unless you chose another folder for them. The app touches only the files of the models it knows. |
| `speech.json` | What you dictated, for as long as the Voice page says, to copy again. |
| `attachments/` | Pictures you pasted into a message, one PNG each. |
| `library/` | The installed skills (`skills/<name>/`), laid out as a Claude Code plugin (`.claude-plugin/plugin.json`), and `library.json`: the repositories you look in and where each skill came from. A skill folder you put in `skills/` yourself works too. |
| `cache/antigravity/run-*/` | What each running Antigravity process unpacked, removed when it ends; leftovers are removed at the next start. |
| `cache/repositories/` | The last download of each repository looked at, read again on the next look. |
| `worktrees/<repository>-<session id>/` | The git worktree of each session that works in one. The app makes and removes them; agents' file tools may work in them as in any folder. |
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

### Releases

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

## Known limits

Deliberate, for now.

- **Codex accounts**: not everything was run against a signed-in account yet (see
  [Codex accounts](#codex-accounts)). `/compact` is not sent to Codex (it summarises by itself), the context's breakdown and a reply's cost
  are not known for it, and its sign-in status is read when the app starts and when you come back to the
  settings.
- **Antigravity accounts**: not run against the real binary yet, and what Google's terms allow an app
  like this one is not settled (see [Antigravity accounts](#antigravity-accounts)). Its plan limits, who
  is signed in, a reply's cost and the context's breakdown are not known for it; its sub-agents show as
  one call with what they returned; the skill library is not given to it; it takes up to a minute to
  start; and a session a used-up quota stopped never goes on by itself. Whether it is signed in is read
  when you come back to the settings or click the account's refresh icon, and for your first account
  that check does not ask Antigravity to use its sign-in: should it say "not signed in" although you
  are, send a message, which does. An error of the model's provider that Antigravity writes as its
  reply is shown as a reply, not as a failed turn.
- **Grok Build accounts**: not run against the real binary yet, and what xAI's terms allow an app like this
  one is not settled (see [Grok Build accounts](#grok-build-accounts)). Its plan limits, who is signed in,
  a reply's cost and the context's breakdown are not known for it; its sub-agents and what it runs in the
  background show only as far as the protocol's own updates say; the skill library is not given to it; it
  wears no logo; and a session a used-up limit stopped never goes on by itself. How much it may do is set
  as its process starts: a session's process is started anew when its agent changes.
- **Worktrees**: merged work is recognised from what your repository knows, so a pull request merged on
  the server counts once you have fetched or pulled (the app does not fetch); until then the
  unused-worktree rule cleans it up. What git ignores in a worktree (build output, a local `.env`) goes
  with it; what `.worktreeinclude` names is copied in again when the worktree is made again, anything else
  is not. Nothing is installed in a new worktree by the app: the agent does that. A session that has started cannot move into or out of a worktree; start a new one.
- **Agents**: no agent-to-agent handoff and no scheduled jobs.
- **API agents**: their subagents share their agent's model and cannot ask you anything, keep a task list
  or start subagents of their own; what they use is in the statistics but not in their session's total.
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
  before turning. An opened picture is not zoomed past the window; a GIF is not decoded, so one you send
  shows as a placeholder.
- **Git**: the side panel shows the repository and switches branches; it does not commit, push, pull or
  create a branch (ask the agent). A diff's long lines scroll sideways (a sideways wheel, or Shift and the
  wheel) by columns of one width, so a long line of wide characters drifts. Of the commits that wait to
  be pushed the newest 50 are read; more are only counted. A commit opens as one diff of all its files
  (a merge against its first parent), cut after the first megabyte. The commits to pull are counted, not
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
  agents' (Codex, Antigravity and Grok Build have their own), and the plan's limits are Claude and Codex
  accounts' (skills work on every provider but Antigravity and Grok Build).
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
  the app. A session resumed after this version tells its agent about diagrams, which changes its
  system prompt once.
- **Notifications**: on macOS they are Script Editor's (they are sent through `osascript`), and neither
  there nor on Linux does a click on one open its session; both are written and unit-tested, and have
  not been run. Windows' are tested up to Windows taking them: how they look in the notification centre
  of each Windows version is not. Linux has no tray icon (that needs a D-Bus client), so there the
  window still minimises.
- **Keeping the computer awake** is tested on Windows. On macOS and Linux it is written and has not been
  run; a Linux desktop that is neither GNOME nor one that listens to systemd's idle inhibitors may go to
  sleep all the same.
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
  words are copied). There is no echo cancellation: what the speakers play is heard too.
- **Releases** are not code-signed: Windows warns when the installer is first run (*More info*, *Run
  anyway*), and macOS when the app is first opened. Only Windows has an installer. The app's own update is
  tested on Windows up to the swap (the checks, the download, putting it in place); on macOS and Linux it
  is written and unit-tested, and has not been run against a real release.

## License

Licensed under either of Apache License, Version 2.0 ([`LICENSE-APACHE`](LICENSE-APACHE)) or MIT license
([`LICENSE-MIT`](LICENSE-MIT)) at your option. The renderer, text engine and widgets come from
[OpenRP](https://github.com/Luvarly/openrp), under the same licenses.

The speech engine is [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp) (MIT). Speech models are
not part of the app: each is downloaded from its maker's or converter's repository on Hugging Face when
you ask, under the license its page states (the arrow beside a model opens it).

The bundled fonts keep their own licenses: Inter and JetBrains Mono (SIL Open Font License),
Twemoji Mozilla (Apache 2.0 code, CC-BY 4.0 graphics) and Lucide (ISC); see `crates/desktop/assets/`.
The outlines of the platforms' marks in `crates/desktop/assets/logos/` are from Simple Icons (CC0); the
marks themselves are trademarks of their owners.
