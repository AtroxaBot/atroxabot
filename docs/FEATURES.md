# Features

Everything AtroxaBot does, in depth. The [README](../README.md) has the short version; how each
account's tool is run is in [ACCOUNTS.md](ACCOUNTS.md), what is not done yet in [LIMITS.md](LIMITS.md).


## Agents and sessions

- **Agents.** An agent is a name, a face (drawn in its colour, or a picture: click the face in its
  editor), instructions, a provider, how much it may do alone, whether it keeps notes, and a voice. The
  sidebar lists them, one under the other; the one you look at is open, with its sessions under it, and
  choosing another folds it as the other opens. The pen on an agent's row edits it. A new name, tagline or
  new instructions reach the sessions it already has as well, each with your next message there, and a line
  in the conversation says so.
- **Sessions.** Every agent has as many sessions as you like (Ctrl/Cmd+N starts one). Replies show as
  Markdown with highlighted code and a copy button, reasoning folds away, and every tool call is a row
  that opens to its input and output. Text can be selected with the mouse, across messages too.
  Sessions are saved as they go and reopen where they were. Click the title in the top bar to rename a
  session (Enter keeps the new name, Esc the old one).
- **Steps in a line.** Three or more tool calls in a row, with the reasoning between them, are one line:
  *Read 6 files, ran 3 commands, made an edit*, with the lines those edits added and removed and how many
  calls failed. A click opens it to every step, another folds it. While the agent is at it, the step it is
  on now stands under the line, always in the same place, so the page keeps still as it works. A subagent
  and a pull request's card are never folded away, and steps you are reading do not fold by themselves.
- **A new session** begins with the message box in the middle of the page and the agent's last sessions
  under it; with the first message it goes down to its place.
- **Pictures in replies.** A picture on disk that a reply shows (`![what](path)`, its path from the
  session's folder or in full, or a code span that is such a path) appears under the paragraph that
  shows it: side by side at their own proportions, a row as tall as fills the width (at most 300
  points), no picture larger than it is. A click opens it over the screen. Agents are told to show a
  picture this way. One that is not there stands as its path; one online is a link to it, never
  fetched; one on another computer (`\\host\share`) is never looked up.
- **Files in replies.** A link in a reply to a file or folder (`[page](theme-options.html)`, its path
  from the session's folder or in full, a `file:` URL, or with a line after it: `main.rs:12`, `#L12`) opens
  it, and so does a code span that names one that is there (`` `src/main.rs` ``), which shows as a link,
  and a path written out in the running text that is there (`docs/plan.md`, `Cargo.toml`, or in full:
  `C:\Users\me\My Files\plan.md`, `~/notes`, with the blanks its folders' names have). Only what is on
  disk is a link, a block looks for at most 32 names, and a word alone at the root (`/users`) is none. A
  Windows path written with its drive shows as it was written: its backslashes are not Markdown's escapes
  (`C:\Users\me\.config\_notes` keeps its `\.` and `\_`).
  A folder opens in the file manager, a picture the app shows over the screen, and a file of a kind
  that only shows (a page, a picture, a PDF, text, an office document without macros:
  `platform::opens_itself`) in the program you chose for it. Anything else (a program, a script, a
  shortcut, source code that a double-click may run) is shown selected in its folder, never started: a
  reply's words may come from a page the agent read. A link to a file that is not there says so.
  Agents are told to link a file this way. However the path is written (`Docs/plan.md` under a Windows
  folder, `C:/project/plan.md`, or `/c/project/plan.md` as Git Bash names it), the file manager is handed
  it the way the system writes it.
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
  the arrows move the caret as ever. A message that still waits to be read comes back first, out of the
  tray, to be changed before the agent sees it.
- **A long message.** The message box grows to eight lines, then scrolls: with the wheel or the bar at its
  right, and back to the caret as soon as you type or move it.
- **Sidebar order.** A session stays where it is, however busy it gets: a new one starts on top, and you
  drag one up or down to put it where you want it. Agents are dragged the same way. Take hold of a row
  anywhere: it follows the mouse, the others make room, near an end of the list it scrolls on, and let go
  the row slides into its place (Esc puts it back where it was). The order is remembered.
- **Give a session to another agent.** Drag it onto that agent: the agent's row and the one you hold take its
  colour, and where you let go the session is that agent's. Hold it there for a moment and the agent opens,
  so that you choose the place among its sessions.
  - From your next message on the new agent answers: with its instructions, its notes, and what it may do
    without asking. What you allowed the first agent for the rest of the session is asked about again. A
    line in the conversation says where it changed hands.
  - The conversation, its folder and worktree, and its provider, model and effort stay as they are. Every
    provider keeps a conversation under the instructions it began with, so the new agent's go along with
    your next message, and again once the conversation was summarised. Nothing before them changes: what is
    cached of the conversation stays cached.
  - What the first agent noted of the project stays with that agent, and what was used so far stays
    counted as its use. A session a lead steers is yours again, and the lead is told.
  - Only a finished session moves: not one at work, with something running in the background, or with a
    message waiting. A lead stays with its agent.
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
  larger than it is. A click on it there zooms in on what you click, and the next shows all of it again;
  the wheel zooms about the mouse, and dragging moves it. It stays sharp, as it is drawn from the picture's
  own pixels, up to eight times its size. The bar at its foot says how large it is, and zooms and fits too
  (or +, - and 0). A click beside it, the cross or Esc puts it away.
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

## The lead

Over an agent's sessions stands *Lead*: one conversation in which the agent works through its other
sessions, so that you need not go from one to the next. Say what you want done, and it finds out what is
there already, divides the work, starts sessions on it, follows and checks them, and reports back. It is a
session like any other (its provider, model and effort are chosen where every session's are), with eleven tools
the app itself answers, but for one thing: it has no folder. Each session has its own, and the lead reads in all
of them.

- **It knows every session of its agent.** It lists them with how each stands (at work and on what, waiting
  for whom, out of usage, failed), its folder and branch, and what was said last; it reads any of them, the
  newest part first, with its task list; and it finds where something was said. It reads what was said and
  a line for each thing done, not what a tool returned: for that it looks in the folder. Another agent's
  sessions it never sees.
- **It divides the work itself.** Say five things in one breath: other projects, and pieces that touch other
  files, go at the same time, a session each; pieces that change the same code go to one session, or one after the
  other; and more of what a session did goes to that session. Say how you want it done, and it does it so. The app
  gives it the facts that takes: who else is at work in a folder as a session starts there, which files each turn
  edited, and which other session edited the same ones. Nothing is forbidden, so two sessions may work in one folder.
- **It chooses what they think with, or you do.** *A new session for this project, on Sonnet, at low.* It starts
  sessions on the provider, model and effort you name, and moves one it steers to others from its next turn on.
  A name that fits several models, or none, is answered with what there is, never guessed at. What you leave open
  is as the lead's own is, unless less or more clearly pays. A provider paid by use, where the lead runs on an
  account, is asked about first.
- **It starts sessions,** each in the folder its work is in. What it wants to start shows on a card over the
  message box: what each is about, what it runs on, where it works, and its whole brief when you point at it.
  *Start* does it, *Always in this chat* lets it start them from then on without asking (as an agent whose
  autonomy is *Full* does), and a no takes what you wrote in the message box along as the reason. A folder you
  never worked in is asked about all the same. In a repository each gets a worktree of its own, unless
  the lead says it changes nothing. At most three are at work at once (*Settings, Sessions*: one to eight); the others start as one is done, or with *Start now*.
- **Your sessions stay yours.** It reads one you started, but writes to it only after you said yes on a card
  in its chat, or handed it over yourself with the lead's button in that session's top bar. Several it asks for are
  one card.
- **Any session it steers is yours again when you want it.** Write in it, or click *Release* over its message
  box: what it is doing goes on, the lead is told, and keeps out until you hand it over again. The lead gives a
  session you lent it back by itself when it is done with it.
- **It answers for you where it can.** A session that asks something asks the lead: a question it answers
  from what you told it or what it can look up, a permission it gives for that one call, never for good. What
  cannot be undone, leaves the computer, touches secrets, goes beyond what you asked or is a matter of taste
  it is told to leave to you. That then stands on a card in its chat with what it says of it, and you answer it there, in
  the session itself, or in words to the lead. What an MCP server asks, and any page to open, is always
  yours. So is a request the lead read and did nothing with by the end of its turn, and any that comes while
  it cannot work (you stopped it, its account is out of usage or signed out, or its process ended before it
  read what you sent).
- **It never waits by looking.** Its turn ends, and the app wakes it when a session finishes, fails or asks:
  all that happened meanwhile in one message, shown as a line for each session that opens it with a click.
  Stop the lead and it stays stopped: its sessions carry on, and what they have to say waits in the tray
  until you click *Let it go on* or write to it. After sixty times woken without a word from you it waits too.
- **What you see.** Its row in the sidebar says how many of its sessions are at work, or *Needs you*, and a
  session it steers has its mark there. In its conversation the sessions it started stand on one board, each
  with the mark of its provider, its model and effort, its folder and what it is doing now; a click opens one. What else
  it did with a session is a line, and all it only looked at one line, which opens to the calls. The side panel
  lists its sessions the same way, and one at work is stopped from there. `@` in its message box names a
  session, which the lead is told by its id: no other is taken for it. What it writes to a session stands there as *Your lead*, never as
  yours, and the session is told who wrote it. Notifications come for what needs you and for the end of the
  work, not for every session that is done.
- **Where it runs.** On Claude accounts, Codex accounts and API providers. Antigravity and Grok Build want a
  person behind every message (see [ACCOUNTS.md](ACCOUNTS.md)): no lead runs on them, and sessions on them
  it only reads. Move a session it steers to one of them and that session is yours.
- Delete it like any session (the bin on its row): the sessions it had are yours again.

## Worktrees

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

Worktrees clean up after themselves (Settings, Sessions):

| When | What happens |
|---|---|
| Its work is **merged** into the branch it came from (fast-forwarded, merged or squashed, into the local branch or what it tracks) | It goes at once, with its branch. |
| Nothing is uncommitted and its session was **unused** for a while (three days, or a day, a week, a month or never) | It goes. Its branch stays while it holds commits that are not merged. |
| That session is used again | Its worktree comes back in the same folder: from its branch, or from the branch it came from as that is now. |
| It has **uncommitted changes** | Never removed by itself. |
| Its session is **deleted** | It goes with it. The armed delete button says how many changes go too; changes it did not know of are kept, as a folder the settings list. |
| A folder is left **without a session** (after a crash, say) | Removed when clean; listed with its size and a remove button when not. The app's branches that nothing uses are deleted once merged, and git's records of folders that are gone are pruned. |

This runs when the app starts, when you come back to its window (at most once a minute), and from
*Clean up now*. Nothing touches a worktree while a turn or an agent's process works in it. The same
page lists every worktree on disk, with what it holds and how much room it takes.

## While the agent works

- **Messages while it works.** The message box stays open. Enter puts what you wrote in a tray above the
  message box, and the agent reads it at its next step, as soon as the tools it is running are done, then
  carries on (the message appears in the conversation where it was read). If the turn ends first, it is
  the next message; several waiting go as one. Until the agent has read it, a waiting message can be
  edited (the pen puts it back in the message box) or removed. The up arrow in an empty message box brings
  the last one back too.
  - *Send now* (Ctrl/Cmd+Enter) stops the step in progress, so the agent reads it at once, with
    everything it did so far.
  - Stop (Esc) stops the turn and puts what waits back in the message box. On a Claude account a
    subagent or a command sent to the background goes on: each is stopped on its own, from its row in
    the side panel.
  - Subagents that go on after the turn ended still show as work: a line under the reply says who, the
    message box keeps its square, and a click on it stops them (Esc does not).
  - Stop always ends a turn: one that has not stopped a few seconds later is ended by Stop pressed
    again. The app then lets go of whatever runs it and no longer hears it; an account's process is
    closed, with all it ran in the background, and the next message starts another that takes the
    conversation up again.
  - A command (`/compact`) waits for the turn to end.
  - A message the agent was handed (a check mark in the tray) can be taken back on a Claude account and with
    an API provider, as long as it was not read: the app asks the engine for it. Codex, Antigravity and Grok
    put it into the turn at once, so there it can no longer be changed.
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
  it does (`git`, `cargo`, `npm`, `gh` and the like); anything strung together or redirected is asked about.
  With an API provider it covers every call of the tool, which it names: *Always allow shell*. To say why not, write it in the message box first: *Deny with reason* (or Esc) then gives
  the agent your words with the no, so it knows what to do instead, and the box is empty again. Codex takes
  no words with a no; there they follow it as a message. A call you denied says *Not run* in the
  conversation, not that it failed; so does one Claude Code turned down itself (a rule, *Read only*, or
  auto mode's classifier). Claude Code marks a whole turn when auto mode could not check a call of it,
  also one that then finished: such a turn has not failed, and its answer is not shown again as a problem.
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
  or press an option's number to pick it, or type an answer of your own. The line for your own answer has
  the number after the last option: press it, or click the line, and the caret is there, where a digit is
  written like any letter (an answer can start with one) and the options' numbers fade, since they are no
  keys there. The line is an option like the others: it is your answer from the moment you go there or speak
  to it. ↑ and ↓ go through the options and the line (where several may be picked, Space picks), and ↑ on its
  first line, a click on an option or Backspace in the empty line goes back to picking. Nothing is lost on
  the way: your words stay in the line, faint, until you come back to them, and a line left empty gives the
  answer back to what you had picked. It wraps and grows with a longer answer, six
  lines and then it scrolls; Shift+Enter starts a new one. Your dictation keys speak to it. Enter goes on,
  and sends once every question is answered; Tab moves between questions; Esc dismisses. A question's words show as a
  reply's do: what they emphasise, their code, and as links the pages and the files they name (see *Files
  in replies*), which open with a click. An answer Codex asks for as a
  secret shows as stars while you type it, is neither shown in the conversation nor saved with it, and,
  like an API key in the settings, cannot be copied or cut out of its field.
- **Subagents.** An agent that delegates shows each subagent as a card in the conversation (what it is
  for, what it is doing, and what it took), and the side panel lists the session's subagents under the tasks,
  each with how it is doing: those at work first, then those that ended, the newest first. The list is the
  same whether you look at the conversation or at one of them, and it stays when you write again; the first
  eight are shown, and *Show all* opens the rest. On a Claude account a helper sent to the background keeps
  working after you write again (the agent may then send it a message, whose row says what about): it stands
  among those at work for as long as Claude Code lists it as running. A click on either opens the subagent's own conversation in the session's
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
  counted in the statistics. Turn it off in Settings, Sessions, *Suggest what to say next* (a session's
  Claude Code then restarts without it at its next message; Codex is simply no longer asked). Not offered
  for API providers, where every guess would be a request the app pays for, nor for Antigravity and Grok
  Build, which are never sent anything a person did not send.

## Providers and models

Each session has its own provider, model and effort.

- **Providers.**
  - **Claude accounts**: the Claude Code you installed, driven with the Claude Agent SDK's protocol, with
    its own tools, permissions, subagents, skills and MCP servers. Several accounts are kept apart; see
    [Claude accounts and Anthropic's terms](ACCOUNTS.md#claude-accounts-and-anthropics-terms).
  - **Codex accounts**: the Codex CLI you installed, driven through its app server, with its own tools,
    sandbox, approvals and sub-agents. Several accounts are kept apart; see [Codex accounts](ACCOUNTS.md#codex-accounts).
  - **Antigravity accounts**: the Antigravity CLI (`agy`) you installed, driven through `agy acp`, with
    its own tools and models. Several accounts are kept apart; see
    [Antigravity accounts](ACCOUNTS.md#antigravity-accounts).
  - **Grok Build accounts**: the Grok Build CLI (`grok`) you installed, driven through `grok agent stdio`,
    with its own tools and models. Several accounts are kept apart; see
    [Grok Build accounts](ACCOUNTS.md#grok-build-accounts).
  - **Claude API**: Anthropic's Messages API with your key.
  - **OpenAI-compatible**: OpenAI, DeepSeek, OpenRouter, Ollama, or any other Chat Completions
    gateway.

  The settings show each tool with its version, its *Update* and its accounts in one place. The dots at the
  end of a provider's row rename it (the first Claude account included), check an account again and take it
  off the list.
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
  it by default), an Antigravity account's from Antigravity (as it was last asked: *Check again*
  behind its dots in Settings, Providers asks again), a Grok account's from what `grok models` lists (each model's levels as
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
    With none left, or with no other account at all, it waits like *Wait for limit refill* does: for the
    first limit to lift, its own account's too, and goes on with that one by itself.
  - *Stop*.

  A model's own week (Fable's, say) stops only that model: an account whose Fable week is full still has
  usage for Opus, so a session on Opus neither waits for it nor passes it over.

  An Antigravity account's session always stops, whatever is chosen here: a person sends
  every message there, and no account is changed by itself (see
  [Antigravity accounts](ACCOUNTS.md#antigravity-accounts)). A Grok Build account's does too, until xAI says
  otherwise (see [Grok Build accounts](ACCOUNTS.md#grok-build-accounts)).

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
  them (when the app starts, with each turn, and when they are asked about as above). An Antigravity
  account shows two groups, Gemini's models and the Claude and GPT ones, each with its 5 hours and its week,
  from Antigravity's own `/usage` (version 1.5.31 or newer), which uses nothing either. Its replies say nothing
  of them, and every question starts Antigravity, so it is asked only as the limits come on screen, when you
  come back to the window or open the statistics (at most every ten minutes), and by the refresh icon. A Grok
  Build account shows none (see [Grok Build accounts](ACCOUNTS.md#grok-build-accounts)).
- **Balance.** A provider that sells from a balance paid in advance and says what is left of it
  (DeepSeek's own API) shows it in the side panel, under what the session used, for the provider the top
  bar names: the amount in the account's own currency, as the provider gave it, with what was paid in and
  what was granted when the mouse rests on it. It is asked about only while it is on screen, and seldom:
  when the panel shows it while the window is in front and it was last asked ten minutes ago or more,
  after a turn on that provider, and with the refresh icon; never on a timer or in the background. A
  balance that is used up shows in red with a link to the provider's page for adding to it, and a turn it
  stopped says so in the conversation. In DeepSeek's peak hours (01:00 to 04:00 and 06:00 to 10:00 UTC,
  Monday to Friday), when it charges twice its usual price, a line says so and when they end.
- **Provider marks.** A provider wears its platform's logo (Claude, Anthropic, OpenAI, OpenRouter, DeepSeek,
  Meta, Gemini, Mistral, Ollama; Antigravity's in its own colours), in the platform's colour where it has one;
  others (Grok Build among them) get an icon. The marks are
  their owners' trademarks, shown only to say which platform a provider is. To use a picture of your own,
  put an image (`png`, `jpg` or `webp`) in `~/.atroxabot/icons/` named after the provider: `claude`,
  `codex`, `antigravity`, `grok`, `anthropic`, or the name in an API's address (`openrouter`, `openai`, …).

## How API agents work

With an API provider, the app runs the agent loop itself, with its own tools: `read`, `write`, `edit`,
`list`, `search`, `shell` (with `job` for what runs in the background), `fetch`, `todo` (its task list),
`ask` (a question to you), `agent` (a subagent), `skill` (with skills installed) and a web search where
the provider has one: on the Claude API Anthropic's web search and fetch, which run on its side, and on
DeepSeek `web_search`, which asks DeepSeek's search engine.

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
  pictures. It is kept with the session, so every later request sends the same bytes. A model that takes
  none (its provider lists it without pictures, or refused one) is shown none: a picture you attach goes
  to it as any other file does, by its path, and it is told why, so that it can tell you. That holds until
  you choose another model.
- **A failed request** is sent again up to six times, as long as nothing of the reply was shown: after a
  dropped connection, a rate limit, a conflict or a server's error, or not when the server says it is of no
  use (`x-should-retry`). It waits as long as the server asks (at most ten minutes), else 2 seconds to a
  minute, some three minutes in all. A server's error that stays is shown with the server's name for the
  request, which its support asks for.
- **A reply that goes wrong** is not left half-said.
  - One that breaks off after it began (the connection closed on it, or its last line came in half) is
    taken back and asked for again, twice at most; what it showed stays to read when that fails too.
    On a call, what was still to be said of it is dropped, and the new one is spoken.
  - One cut off at the model's output limit stays, and the model is told to go on from where it stops,
    in smaller steps, up to three times in a row. A tool call it was still writing never runs.
  - One that says and does nothing is asked for once more; should it stay empty, the turn says so
    instead of ending without a word.
- **Each provider in its own way.**
  - Anthropic's API gets Messages: the prompt cache, Claude's thinking replayed unchanged, old tool
    results cleared once the context passes 100,000 tokens (at least 20,000 at a time, the latest eight
    kept, and never your answers, the task list, a skill or a subagent's answer), and the conversation
    summarised by the server near its limit.
  - OpenAI gets its Responses API with nothing stored on its side: a reasoning model's encrypted
    reasoning goes back with its reply, so it keeps it between tool calls, and the session's id keeps the
    conversation on OpenAI's cache.
  - Every other provider gets Chat Completions, and a reply goes back to the model as it arrived, its
    reasoning included (DeepSeek's and Moonshot's `reasoning_content`, and OpenRouter's
    `reasoning_details`, which carry Gemini's thought signatures). OpenRouter is also asked
    to cache Claude (which it does not by itself), given the effort in its own field, and told the
    session's id, so the conversation stays with the provider that holds its cache.
  - DeepSeek's own API (`api.deepseek.com`) is asked as its documentation says. The effort menu holds
    the levels its model list names (*Low*, *High*, *Max*) and *None*, which turns thinking off. While it
    thinks, every earlier reply goes back with its reasoning (an empty one where another model wrote the
    reply), which DeepSeek requires once tools are in play; should it refuse what went back all the same,
    the conversation goes on without thinking and says so, until it is summarised or you choose another
    model. A reply of a model in its list may be 131,072 tokens long (DeepSeek's own default cuts a long
    file off). Costs are counted at its listed prices, twice that in its peak hours,
    and a turn its servers gave up on for lack of capacity is asked for again. Once the balance is used
    up, the turn says so and where to add to it (see *Balance*).
  - On DeepSeek the agent searches the web with `web_search`: DeepSeek's Search API, at the address and
    with the key the conversation uses already. It answers a query with up to 20 pages (10 unless the
    agent says), each with its title, address, date and a summary; the agent reads a page whole with
    `fetch`. Like `fetch` it goes online, so it is asked about unless the agent's autonomy allows it. A
    search that finds something costs what DeepSeek charges for one ($0.75 for a thousand), counted with
    the reply that reads it; one that finds nothing or fails costs nothing, and one that was too busy is
    asked twice more first. Subagents search too.
- **Full context.** A context that fills up is summarised: what came before the prompt when a turn
  begins, and mid-turn everything, the turn's own work included, after which the agent carries on. The
  summary is asked for the way the turn's own requests are (the same tools, its replies as they arrived,
  the same effort), so the provider reads the conversation from its cache and only the summary is paid
  in full; a conversation that outgrew the context is summarised in plain words, without tools or
  pictures. What a summary used is in the statistics. A provider that names its window when it is
  exceeded is believed from then on. A prompt that alone is too much for the model ends the turn
  saying so.
- **A fixed system prompt.** An API agent's system prompt (its instructions, its folder, a worktree, its
  tools, the project's instruction files and its notes) is made at the session's first turn and kept with
  the session, so the cache stays valid, and so does Claude's kept reasoning, which Anthropic refuses
  under a changed prompt. What you change of the agent goes with your next message instead; a change to its
  notes reaches a session after `/clear`, and every new one. Should Anthropic refuse a session's kept reasoning all the same (one saved by an older version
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

## Skills, integrations and memory

- **Skills** (Settings, Skills). Folders of instructions (a `SKILL.md` and the files it needs) that every
  agent has, on every Claude account and every API provider. An agent sees each skill's name and
  description and reads the rest only when a task calls for it.
  - Skills come from repositories. Anthropic's `anthropics/skills` is listed from the start; *Add a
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

## Side panel, spotlight and statistics

- **The side panel** (the last icon of the top bar). Where the window is too narrow to set it beside the
  session, it floats over the session under the top bar; Esc or a click outside it puts it away. Taller
  than the window, it scrolls as one, its changed files with the rest.
  - What the session used and how full its context is. The tokens are those of every request made for
    it: each step of a turn reads the conversation again, and its subagents make requests of their own.
    The context is what the next request reads: what the last one held and wrote, not what a turn of
    many requests wrote in all. Both move while a turn works, however long it takes: a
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
    session, or the moving one while a subagent works), so it can finish and the agent can answer it. Should the process end anyway (it
    stopped, or the session's next message goes with another account), a line in the conversation says
    which task or subagent was stopped with it, and that subagent's card says it was. What a subagent runs in the background is the subagent's: it shows in
    the subagent, not as lines in your conversation. Nothing of it outlives the app.
  - The git repository of the session's folder: the branch (a click switches it), how it stands against the
    remote, and the changed files with their added and removed lines (a click opens the diff). What was
    committed is no change any more, and moves down: to *To push* until it is pushed, then to *Pushed*,
    where it stays for 24 hours (*Committed* in a repository without a remote). Each commit shows the first
    line of its message, the newest five until *Show all* is clicked. Resting the mouse on one shows its
    message in full, who wrote it, when, and how many files it changed; a click opens all it changed as a
    diff. *On other branches* names those that hold commits no remote has, and how many.
    The arrow on a pushed commit (under the mouse) and beside the branch opens its page on the web: on
    GitHub, GitLab, Bitbucket, Azure DevOps, Codeberg and Gitea. The rest works with any remote.
    Where a branch is on the remote is looked up there, also when it was pushed without being told to
    follow it, and a branch the remote deleted after a merge says so: what you commit on it since is listed
    as still to push, what the merge took in (squashed too) is not.
    Committing and pushing are the agent's: the panel only shows. It uses your installed `git` and reads
    the repository again as the agent works (after a command or an edit), when a turn ends and when you
    come back to the window. What the remote has is as git last heard: the refresh button asks it now
    (`git fetch`, with the sign-in git has), and says when it was last heard from. A branch on a GitHub pull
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

## Speaking instead of typing

Off until you ask for it. Nothing of it is downloaded, loaded or listening before you choose a speech model
in Settings, Dictation; from then on a microphone stands under the message box, and the keys you choose dictate
into any program.

- **It hears on this computer.** A speech model runs on your graphics card (Vulkan on Windows and Linux,
  Metal on macOS) or, where there is none, on the processor. The sound of your voice never leaves the
  computer, and the microphone is open only while you speak. The model is loaded when you first speak
  (the very first time on a graphics card that takes up to half a minute, after that a second or two) and
  put away after ten minutes without use, or as long as you say.
- **Models.** *Speech model* on the Dictation page opens a page of its own, which lists those that hear the language you speak: the three that suit
  it best side by side, each with how long you wait once you stop, how many words of a hundred it gets
  wrong, its languages and when it gets your own words (told them while it listens, or put right
  afterwards); then the others. The wait is your computer's once a model has listened on it: measured for
  that model on what you said, worked out for the others ("About"); before that it is a word for a laptop
  without a graphics card. Rest the mouse on it to see which. What is on this computer
  already always shows. A model is a click to download (its size is on the button; a download can be
  paused, and goes on where it stopped), to use and to delete. A download becomes a model only when it has
  the size and the SHA-256 the app knows for it. The models are kept in `~/.atroxabot/speech/` or in the
  folder you choose on the page, and move along when you choose another.
- **In the message box.** Click the microphone and speak: your words show at the caret as they are heard,
  those that may still change fainter. Click the tick when you are done, or hold the microphone down while
  you speak and let go. Enter finishes and sends as soon as it is written; Esc forgets what was said. What
  you say only ever lands in the message box: sending stays yours. With AtroxaBot in front, the keys below
  are this microphone: held or tapped, your words stand at the caret, with no bar and no sound.
- **In every other text box of the app**, with the same keys: your own answer to a question, an agent's name,
  description and instructions, the fields of the settings, a session's title, what you search for. Whichever
  you type in shows what is heard at its caret and the sound of it at its end. Enter finishes, and gives the
  answer or keeps the title; Esc forgets what was said and leaves the rest as it is. Picking an option
  instead puts the option in the place of what you were saying. Words go to the box they were begun in, also
  when you type elsewhere by the time they are written; when that box is gone they are on the clipboard. A
  name or a search gets no full stop. What is marked is written over, as when you type. API keys, the
  variables of an MCP server and secret answers take no speech, and say so. With nothing to type in on
  screen, the words are copied.
- **In any program.** Once you chose a model, Ctrl+Space dictates wherever you are; choose other keys on
  the Dictation page (any chord; on Windows modifier keys alone too), or none. Hold them while
  you speak and let go: the words are typed where your cursor is. A short press keeps listening until you
  press again (a switch). You can paste a picture, or go to another window, and go on speaking: after a
  short press nothing more is needed, and keys that are held while you switch windows may be let go of. What
  you say to AtroxaBot stays for AtroxaBot, wherever you look meanwhile: the bar shows over the other
  program that it still listens, and for whom; press the keys to finish, there or back in the app. What you
  began in another program goes where you type as you finish. Esc forgets it at any moment until the words are there: while you speak, while
  they are written and while the model is still being loaded. A small bar at the top of the screen (or the
  bottom) shows that you are heard and what was heard so far, then what it waits for, and after two seconds
  of waiting that Esc is the way out. Keys pressed while the last words are still being written start the
  next dictation as soon as those are there. Other keys of your choosing type what you said last once
  more. The words are pasted (the clipboard is as it was afterwards, and clipboard histories are told to
  leave them out); with typing off, or where the program in front does not let the app type, they are
  copied and the bar says so. On Windows the app knows when the program has read them: a slow program is
  waited for rather than handed your old clipboard, and when nothing took them (no text field had the
  keys) they stay on the clipboard and the bar says so. The words are fitted to what stands there: a space before them where one is
  missing, and no capital where your sentence goes on ("We went home" + "And then we slept." reads "We
  went home and then we slept."). "I", your own names, abbreviations, days and months keep theirs, as does
  German. For this the app asks the program in front for the few characters before your cursor (Windows
  and macOS; never a password field, never a terminal, and they are not kept); the message box fits them
  the same way. Where a program does not say, the words go in as they were heard, and *Add a space after
  it* on the Dictation page puts a space after them. A soft click says when it starts listening (two taps), and one
  when it stops. While the microphone listens, the music and videos of other programs are lowered, and come
  back when you are done (Windows). *Music and videos* on the Dictation page says what becomes of them: they
  stay as they are, are lowered, or are paused where they can be (a browser's video, a music player) and play
  again after.
  Should another program write while you dictate (one that listens to the same keys writes what you said
  as well), the app says so once, on Windows: give one of the two other keys.
- **Ready before you speak.** A graphics driver prepares a model once for every program, which takes it
  a third of a minute. A copy of the app that never had your model ready (a first start, another folder,
  a new version) loads it once as it starts, so that your first words do not wait for that.
- **What is written.** "Uh" and words said twice are left out. With *Break the line when I say so* on,
  "new line" starts a new line and "new paragraph" leaves an empty one between, in English and in the
  language you speak (Dutch, German, French, Spanish, Italian, Portuguese); "add a new line" stays words.
  In a terminal a line break would run what stands there, so it is written as a space. Your own names and words (*Your names
  and words*) are told to the models that take them, and what a model keeps hearing
  instead is replaced. A sign is written for what you say stands for it ("at sign" for @), against the word
  it belongs to ("@Jerry", "20%"). With nothing to write, what you name is left out ("you know"), and the
  sentence around it stays one. A provider of yours can tidy what was said (*Have it tidied by*): what was misheard is put
  right and what you took back is left out. It is off by default, sends the words and never the sound, is
  offered for API providers and Claude accounts only, and is never in the way: after six seconds, or when
  what comes back cannot be a cleaned copy of what you said, your words stay as they were heard.
- **Remembered.** What you dictated is kept for a week (or a day, a month, not at all) in
  `~/.atroxabot/speech.json`, and listed on the Dictation page to copy again.
- **Linux.** Under X11 it works as above. A Wayland desktop lets no program watch the keys: bind a key of
  your desktop to `atroxabot --dictate toggle` (or `start`, `stop`, `cancel`) instead; the words are typed
  with `wtype` where it is installed and copied otherwise. In AtroxaBot's own window your keys work there
  too.

## Voice calls

The phone in the top bar calls the agent; it is there once the voice provider that agent speaks through
has a key. It listens until you pause, transcribes, answers, and speaks
sentence by sentence; talk over it and it stops. Speech comes from **Fish Audio** or **ElevenLabs** (add
one in Settings, Calls, and pick a voice per agent). A call is part of the session, so it can be read
back. M mutes, Esc hangs up. Use headphones: there is no echo cancellation.

With a speech model on this computer (see above) a call hears with it rather than through the provider:
your voice stays here and hearing costs nothing, while the agent's voice still comes from the provider.
*Listen on this computer* in Settings, Calls turns that off.

## The app

- **Looks.** The app draws its own title bar. The sidebar sits on the window, the session floats beside it
  on a rounded canvas, and beside those the agent you look at and each part of the side panel lie on
  sheets of their own; the agent editor, the settings, the statistics, the spotlight, a file's diff and a
  picture open over them. Four themes: Black (the default), White, Amber and Deep Ocean. What is there to
  press, what needs you and the session that is open wear the colour of the agent you look at (Settings,
  Appearance, *Each agent's own colour*; off, they wear the theme's own). The settings and whatever else
  opens over the app always wear the theme's own. What opens, folds and changes places
  moves on a spring that settles in about a quarter of a second, and stands still when your system asks for
  less motion. Zoom with Ctrl/Cmd + and -; the smallest the window goes grows with the zoom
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
  waits, the question); *Show what was said* off keeps both out, for a shared screen. *When* says
  when: while you are in another app (the default), only while the window is hidden or minimised, or
  always, which leaves out only the session on screen. *Not for short turns* keeps quick answers
  quiet; a turn you stopped yourself, and one that goes straight on with what you sent meanwhile, is
  never told. *Play a sound* is there too, and so is whether the taskbar button flashes (the Dock
  icon bounces) for the same news.
  - Windows shows them through the tray icon, so the icon is by the clock while one may still be
    answered: a click on the notification opens the session it is about, and coming back to the window
    takes both away.
  - macOS shows them through `osascript`, so they appear as Script Editor's, and a click cannot lead
    back to the session. Linux uses `notify-send` (libnotify), where a click does nothing either.
- **Keeping the computer awake** (Settings, General; off unless you turn it on). While an agent
  works or a call runs, the computer does not go to sleep by itself; the screen may still turn off, and
  you can still put it to sleep yourself. It ends with the last turn, and with the app however it
  ends. Windows is asked directly (`SetThreadExecutionState`); macOS runs `caffeinate`, Linux
  `gnome-session-inhibit` on GNOME and `systemd-inhibit` elsewhere.
- **Keeping cores free** (Settings, General; off unless you choose a number; Windows and Linux). An agent's
  builds, renders and tests can take the whole processor, and everything else on the computer stands still.
  Choose how many of the computer's cores they leave alone: *2 of 8* keeps two for your other programs, and
  agents may use the other six in full. It holds for all that runs for an agent (its own process, its
  commands, its MCP servers and what those start), also what is running when you choose it, and *Off* gives
  every core back. The app itself, dictation and what you open from the app are not held to it. What an agent
  runs takes longer for it when it would have used every core.
- **Streamer mode** (Settings, General; Ctrl+Shift+H from anywhere, or the spotlight). For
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
| + / - / 0 on a picture or a diagram opened large | Zoom in / out / fit |
| Tab | Take the suggested next message |
| `@` / `/` | List the folder's files / the commands and skills |
| Ctrl+V | Paste a picture or copied files |
| Enter / Esc on an approval | Allow / deny (with what is written in the message box as the reason) |
| 1, 2, 3 … on a question | Pick that option; the number after the last one writes an answer of your own |
| Ctrl + / Ctrl - | Zoom |
| Ctrl+Shift+H | Streamer mode on / off, whatever is open |
| ↑ / ↓ on a question | Through its options and the line for your own answer; where several may be picked, Space picks |
| Shift+Enter in your own answer to a question | A new line |
| Enter / Esc while you speak to a text box of the app | Finish and send (or go on) / forget what was said |
| The keys you chose in Settings, Dictation | In any program: hold to dictate there, a short press to keep listening, also in another window; Esc forgets it. With AtroxaBot in front they speak to the text box you are in |
| M / Esc on a call | Mute / hang up |
| Ctrl+Q | Quit |
