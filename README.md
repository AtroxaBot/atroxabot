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

You make agents. Each has a name, a face, instructions and as many sessions as you like, each working in
a folder (or a git worktree) of its own. An agent thinks through your **Claude**, **Codex**,
**Antigravity** or **Grok Build** account, **Anthropic's API**, or any **OpenAI-compatible** gateway, and
a session can move between them at any time.

Windows, macOS and Linux. Pure Rust, drawn on the GPU: no web view, no UI framework.

## At a glance

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/screenshots/panel-worktree.webp" alt="A session working in its own git worktree: the side panel shows its branch, two commits to merge and five changed files"><br>
      <b>Worktrees that clean up after themselves.</b> One switch gives a session its own branch and folder.
      Merged work goes by itself; uncommitted changes are never touched.
    </td>
    <td width="50%" valign="top">
      <img src="docs/screenshots/menu-provider-private.webp" alt="The provider menu of a session: two Claude accounts, OpenRouter, Codex, Antigravity and Grok Build, with the one in use ticked"><br>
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

## Install

Get it from the [latest release](https://github.com/Atroxabot/atroxabot/releases/latest) or
[atroxabot.com](https://atroxabot.com):

| System | Download | Then |
|---|---|---|
| **Windows** (x64) | `AtroxaBot-Setup-x86_64.exe` | Run it. No administrator needed. |
| Windows, portable | `atroxabot-windows-x86_64.zip` | Unpack and run `atroxabot.exe`. |
| **macOS** (Apple silicon) | `atroxabot-macos-arm64.tar.gz` | Move `AtroxaBot.app` to Applications. |
| **Linux** (x64) | `atroxabot-linux-x86_64.tar.gz` | Unpack and run `./install.sh`. |

The releases are not code-signed yet: Windows warns the first time (*More info*, *Run anyway*), and so
does macOS (allow it under System Settings, Privacy & Security).

The app never updates by itself: Settings, General, *Check for updates*, and it only takes a release
signed with AtroxaBot's key. Removing it leaves your agents, sessions and settings in `~/.atroxabot`.

## What you need

One of these:

| To use | You need |
|---|---|
| A **Claude** account | [Claude Code](https://code.claude.com/docs/en/setup) |
| A **Codex** account (ChatGPT plan or OpenAI key) | The [Codex CLI](https://developers.openai.com/codex) |
| An **Antigravity** account (Google) | The [Antigravity CLI](https://antigravity.google) |
| A **Grok Build** account | The [Grok Build CLI](https://docs.grok.com/build/overview) |
| **Anthropic's API** | An API key |
| An **OpenAI-compatible gateway** (OpenAI, DeepSeek, OpenRouter, Ollama, …) | Its address, and a key if it needs one |

You do not have to install a tool first. *Install* and *Sign in* are buttons in Settings, Providers: each
opens the maker's own installer or sign-in in a terminal you can see.
[More about the tools](docs/ACCOUNTS.md#do-i-have-to-install-claude-code-first).

Optional: **Git** for worktrees and the side panel's view of your repository (on Windows, Git for
Windows also gives API agents a Bash to run their commands in), the **GitHub CLI** for pull requests, and
a **Fish Audio** or **ElevenLabs** key for voice calls.

## Getting started

1. **Make an agent.** The first start opens the agent editor: a name, instructions, a provider and how
   much it may do alone.
2. **Pick a folder.** The folder chip at the right of the top bar says where the session works.
3. **Talk to it.** Type and press Enter. The model and effort are under the message box.

## Features

The short version. [docs/FEATURES.md](docs/FEATURES.md) describes each one in full.

**[Agents and sessions](docs/FEATURES.md#agents-and-sessions)**

- Any number of sessions per agent, each in a folder of its own. Drafts are kept; a session can be
  forked at any message.
- Edits show as diffs, pull requests as cards, Mermaid blocks as diagrams; pictures and files in a
  reply open with a click.
- `@` lists the folder's files, `/` the commands and skills. Ctrl+F finds text in a session.

**[A lead](docs/FEATURES.md#the-lead)**

- One chat per agent that knows all its other sessions: it divides what you ask, starts sessions on the
  model you name, steers and checks them, answers what they ask where it can, and comes to you only when it needs you.

**[Worktrees](docs/FEATURES.md#worktrees)**

- One switch gives a session a git worktree and branch of its own, so sessions never step on each
  other. It is removed once its work is merged, and never while it holds uncommitted changes.

**[While the agent works](docs/FEATURES.md#while-the-agent-works)**

- Keep typing: what you send waits in a tray and is read at the agent's next step. *Send now*
  interrupts it; Stop always ends the turn.
- Approvals and questions arrive as a card over the message box. How much an agent does without
  asking is its autonomy.
- Subagents and the agent's task list show in the conversation and the side panel.
- Claude and Codex accounts suggest your next message: Tab takes it.

**[Providers and models](docs/FEATURES.md#providers-and-models)**

- Several accounts of each kind, side by side. Swap a session's provider, model or effort and the
  conversation carries on.
- When an account runs out, the session waits for the refill and goes on by itself, or moves to an
  account with usage left.
- Your plan's limits and what a session used are always in view. API keys stay on this computer and
  are only sent to the address they were saved for.

**[Skills, integrations and memory](docs/FEATURES.md#skills-integrations-and-memory)**

- A skill library every agent shares, installed from any repository of skills.
- MCP servers, local or remote, whose tools every agent gets.
- Notes an agent keeps between sessions: its own, and one file per project.

**[Speaking](docs/FEATURES.md#speaking-instead-of-typing)**

- Dictate into any text box here, and into any other program, with a key you choose. It is heard on this
  computer, by a model you pick; nothing is downloaded until you do, and nothing is sent by itself.
- [Call an agent](docs/FEATURES.md#voice-calls): it listens until you pause, answers out loud, and
  stops when you talk over it.

**[The app](docs/FEATURES.md#the-app)**

- [Spotlight](docs/FEATURES.md#side-panel-spotlight-and-statistics) (Ctrl+K) finds any session;
  statistics show what was used by day, provider, model and tool.
- Four themes that wear the colour of the agent you look at, system notifications when an agent needs you, and agents that go on working when
  you close the window.
- Streamer mode hides email addresses, keys and other sessions' names while you share your screen.

## Keyboard shortcuts

Ctrl on Windows and Linux, Cmd on macOS. [All of them](docs/FEATURES.md#keyboard-shortcuts).

| Keys | Does |
|---|---|
| Ctrl+N / Ctrl+Shift+N | New session / new agent |
| Ctrl+K | Spotlight |
| Ctrl+F | Find in the session |
| Alt+← / Alt+→ | The session you looked at before / the one you came back from |
| Enter | Send; while the agent works, put in line for its next step |
| Ctrl+Enter | *Send now*: stop the step in progress and send what waits |
| Esc | Stop the turn; close whatever is open |
| Tab | Take the suggested next message |
| Enter / Esc on an approval | Allow / deny |
| Ctrl + / Ctrl - | Zoom |
| Ctrl+Shift+H | Streamer mode |

## Your accounts and their terms

AtroxaBot runs the Claude Code, Codex, Antigravity and Grok Build that are installed on your computer,
exactly as their makers publish them. It never bundles or changes them, never reads or stores their
credentials, and never signs you in itself: signing in is the tool's own command, in a terminal you see.
Antigravity and Grok Build sessions do nothing by themselves: a person sends every message.

[docs/ACCOUNTS.md](docs/ACCOUNTS.md) says how each tool is run and what its maker's terms allow.

## For developers

```sh
cargo run --release -p atroxabot
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

The speech engine is C++ that the build compiles: it needs CMake and a C++ compiler, and on Windows and
Linux the Vulkan SDK.

- [Building, the code's layout, what is kept on disk, releases](docs/DEVELOPING.md)
- [Known limits](docs/LIMITS.md)
- [How speaking is put together](docs/VOICE.md)

## License

Licensed under either of Apache License, Version 2.0 ([`LICENSE-APACHE`](LICENSE-APACHE)) or MIT license
([`LICENSE-MIT`](LICENSE-MIT)) at your option. The renderer, text engine and widgets come from
[OpenRP](https://github.com/Luvarly/openrp), under the same licenses.

The speech engine is [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp) (MIT). Speech
models are not part of the app: each is downloaded from its maker's or converter's repository on
Hugging Face when you ask, under the license its page states.

The bundled fonts keep their own licenses: Inter and JetBrains Mono (SIL Open Font License), Twemoji
Mozilla (Apache 2.0 code, CC-BY 4.0 graphics) and Lucide (ISC); see `crates/desktop/assets/`. The
outlines of the platforms' marks are from Simple Icons (CC0); the marks themselves are trademarks of
their owners.
