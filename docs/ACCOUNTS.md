# Accounts and their terms

How AtroxaBot runs the tools your accounts live in (Claude Code, Codex, Antigravity, Grok Build), and
what each maker's terms allow an app to do with them. This is the reference the code is held to: read
the pages it links before changing how a tool is started, how it signs in, or what a session does by
itself.

## Do I have to install Claude Code first?

Only for Claude accounts, and AtroxaBot can do it for you. It runs the Claude Code that is installed on
your computer; it does not include its own copy, and it never signs you in itself (see
[Claude accounts and Anthropic's terms](#claude-accounts-and-anthropics-terms)). Without Claude Code,
everything else works: API providers, Codex, Antigravity and Grok Build work as usual.

While Claude Code is missing, Settings, Providers says so on the row over the Claude accounts, with
**Install**. It opens a terminal running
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

**Updating a tool** is in Settings, Providers too: each tool stands over its accounts there, with its
version. *Update* opens a terminal running the tool's own command: `claude update` for Claude Code (which
also updates itself in the background), `codex update` for Codex, `agy update` for Antigravity (which
updates itself too) and `grok update` for Grok Build. AtroxaBot never updates a tool by itself.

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
- **An agent's [lead](FEATURES.md#the-lead)** has tools the app itself answers. They go to Claude Code the way the
  official SDK's in-process MCP servers do (`sdkMcpServers` in `initialize`, then `mcp_message` over the same
  pipes): no server is started, and only a lead's process has them. A lead and its sessions are Claude Code
  sessions of the account you chose, started because you asked for the work, at most as many at once as you set.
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
newline-delimited JSON on its standard input and output, permission prompts answered from the app. A
message you wrote is sent as typed by a person (`origin`); one of an agent's lead, or news the app gives a
lead, is sent without that mark and says in its words who it is from. And `--replay-user-messages` has Claude Code say when a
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
  instructions, on top of Codex's own; your `AGENTS.md` files are Codex's to read. Codex keeps the ones a
  thread began with: one you gave to another agent, or whose agent you rewrote, is told so with
  `thread/inject_items` as it is resumed. The app's MCP servers and the skill library are given to Codex for the run
  (`-c mcp_servers.…`, `skills/extraRoots/set`): nothing is written to an account's own configuration.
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
- **An agent's [lead](FEATURES.md#the-lead)** has its tools as `dynamicTools` of its thread, which the app server asks
  the app to run (`item/tool/call`). Codex calls these experimental.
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
  binary is run, never a `.cmd` launcher. It tells Antigravity it is AtroxaBot, nothing else. The
  models are the ones Antigravity offers any client: Google's own, and since late 2026 (seen with 1.6.3)
  Claude's as well, which it used to keep for the editors it lists.
- **Installing** is Google's own installer (`irm https://antigravity.google/cli/install.ps1 | iex` on
  Windows, `curl -fsSL https://antigravity.google/cli/install.sh | bash` elsewhere), started by *Install*
  in a terminal you see. The app never downloads or places Antigravity itself. **Updating** is
  Antigravity's own `agy update`, which [Google's page of its commands](https://antigravity.google/docs/cli/reference)
  gives, started by *Update* the same way. Antigravity also updates itself in the background as it runs
  ([Google's page](https://antigravity.google/docs/cli/troubleshooting) says how to turn that off);
  *Update* is for not waiting for that. Its accounts are asked again afterwards, which says the new version.
- **Signing in** is Antigravity's own. *Sign in* opens its `agy acp --login` in a terminal. A session
  that Antigravity tells it needs a sign-in asks it to use the one it has (the protocol's `authenticate`,
  with `oauth-personal`, which is what Google's page on `agy acp` has a client do): signed in, nothing
  more happens; not signed in, Antigravity opens Google's sign-in in your browser and the session goes
  on once you are through with it, or the session says that you are not signed in. The check in
  Settings asks that only of an account you added, which cannot open a browser; your first account is
  never asked there, so that looking at the settings opens no page you did not ask for. The sign-in
  itself never leaves Antigravity: the app never reads, copies, stores or sends it.
- **Plan limits.** The side panel and the statistics show where the account's quota stands: five hours and a
  week for Google's own models, and the same for the Claude and GPT models it offers. The app asks
  Antigravity's own `/usage` over `agy acp`, which offers it since version 1.5.31 and answers it
  [without a turn of the model](https://antigravity.google/docs/cli/acp/), so asking uses nothing. Antigravity
  asks Google with the sign-in it keeps; the app sees only the answer. It is asked **only when you look**:
  when the limits come on screen, when you come back to the window or open the statistics (each at most every
  ten minutes), and when you click the refresh icon by them; never on a timer. Each time, Antigravity is
  started for it in a folder of no project, and the empty conversation that leaves is removed again. Google
  documents the command, not the words of its answer: should they change, the panel says so. Other apps read
  the limits by taking the sign-in out of Antigravity's files, which Google's terms forbid, or run
  `agy usage --json`, which knows only the first account: for another one, its sign-in would have to be copied.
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
  date (after Antigravity updated itself, say), and *Check again* behind the dots of the account's row in
  Settings, Providers asks anew.
- **When an account's quota is used up** Antigravity refuses the turn, and the session stops there and
  says so, whatever *When an account runs out* is set to. It neither tries again later nor moves to
  another account by itself: a person drives every Antigravity session here, and changing accounts to get around a
  quota is not what an account is for. You send it on, or move it to another provider, yourself.

### What Google's terms allow

Read on 2026-12-23; they change, so read them again before you rely on this. Nobody at Google has
looked at AtroxaBot or approved it.

**What is written.** The terms were rewritten around 1 December 2026, and say now what was argued about before.

- [Antigravity's Additional Terms](https://antigravity.google/terms), section 6, still forbid using
  "entitlements or credentials (such as OAuth tokens)" of the service outside it, "modifying or bypassing the
  Antigravity runtime", making it "a raw model proxy", and "sharing, pooling, or reselling individual
  entitlements across multiple users". They now say that "running the unmodified Antigravity harness through
  its supported interfaces" is permitted, and give as examples "wrapping it with a third-party user interface
  (e.g., via agent client protocol)", calling it as a tool or subagent from another harness, and "using the
  Antigravity CLI in headless mode". A breach may cost the Antigravity access, with a way to appeal, and not
  the Google account.
- [Antigravity's FAQ](https://antigravity.google/docs/faq) says the same: a third-party interface over the
  Agent Client Protocol and `agy -p` are permitted, the sign-in inside other software is not. What it said
  before of changing accounts automatically is no longer there, and nothing else allows it.
- Google's page on [`agy acp`](https://antigravity.google/docs/ide/extensions/acp/) says "Any ACP client
  can launch Antigravity CLI", that it uses the sign-in you made with `agy` or `agy acp --login`, and
  that without one "the client can ask you to sign in" with `oauth-personal` (a Google account in the
  browser), a Gemini API key (`GEMINI_API_KEY`) and others. It lists the flags the app passes, and names
  `/usage` among the commands, "to view session token usage, context usage, and account quota without
  consuming a model turn". See also [the CLI's page](https://antigravity.google/docs/cli/acp/).

**What the app holds itself to is stricter**, and stays so until its owner decides otherwise: a person drives
every session, and no account is changed by itself. The table below was made under the older terms, and says
where the new ones differ.

**How the older terms were explained.** Read to the letter, they forbade every app that is not
Google's, while the page on `agy acp` invited any client. People answering for the project on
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
| Reading Antigravity's stored sign-in, or using it outside the binary (how other apps read plan limits) | Forbidden, then and now | Never |
| Asking `/usage` over `agy acp` | A supported interface, so permitted; Google's page describes it. On a timer: not said | When the user looks, never on a timer, see *Plan limits* |
| Running `agy -p "/usage"` for the limits | [Not supported](https://discuss.ai.google.dev/t/tos-clarification-read-only-agy-p-usage-credits-from-acp-clients-or-native-quota-surface/203283) in November; the new terms permit headless mode, and [asked about it](https://discuss.ai.google.dev/t/third-party-acp-chat-integration-and-quota-reporting-under-revised-section-6/208377) nobody has answered | Not done |
| Several sessions at once, each started by the user | Allowed; they share one quota | Yes |
| Messages nobody sent: a session that goes on by itself, a loop, something that runs unattended | Forbidden with a Google account sign-in; the new terms permit headless mode | An Antigravity session never goes on by itself, see *When an account's quota is used up* |
| Changing accounts automatically | Forbidden; the new terms do not mention it | Never: you choose the account |
| Antigravity as the engine behind another coding agent | Forbidden; the new terms permit calling it as a tool or subagent, not as a raw model proxy | Nothing in the app does this |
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
above and from how other clients drive `agy acp`. What an account offers and where its quota stands were asked
of the real binary (1.6.3); **a whole session has not been run against it yet**: expect rough edges.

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
