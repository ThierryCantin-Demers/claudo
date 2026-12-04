# Working on claudo

Guidance for an agent picking this project up. Read this before changing code.

## What this is

A native GUI over the **Claude Code CLI**. `core` spawns `claude -p` and parses its
`stream-json` output. The CLI owns auth and the agent loop, which is how the app runs on
the user's Claude subscription without touching tokens.

Read [README.md](README.md) for the feature list and [PLAN.md](PLAN.md) for design rationale.

## Architecture invariants

Do not break these without discussing it first.

1. **Frontends are dumb.** They render `ServerEvent`s and emit `Command`s. No conversation
   state, streaming reassembly, or tool orchestration in a frontend crate. If reasoning
   creeps into `frontends/*`, it belongs in `core`.
2. **Frontends never depend on `core`.** They depend on `protocol` and `transport` only.
   Breaking this makes the wasm build pull process and filesystem code.
3. **All CLI specifics stay in `core/src/engine/cli.rs`.** Flag names and `stream-json`
   shapes are the fragile part; isolate them so a CLI change touches one file.
4. **The CLI is the only engine.** There is no direct API path. A conversation set to bill
   API credits runs the same `claude -p` with `ANTHROPIC_API_KEY` from
   `$XDG_CONFIG_HOME/claudo/api-key`, which a Max, Ultra or Team plan's monthly API credits
   cover as Agent SDK usage; every other process has the variable removed.

## Commands

```bash
cargo xtask --help                           # every project command (xtask/)
cargo build --workspace                      # everything EXCEPT libcosmic
cargo clippy --workspace --examples          # keep clean
cargo run -p claudo-egui --release           # native app

cargo xtask web                              # wasm bundle -> crates/frontends/egui/dist
cargo run -p claudo-daemon                   # serves bundle + WebSocket, prints token URL
cargo xtask install-daemon                   # systemd user service, prints the page's link
cargo xtask install-team --name team         # the team page as a service, at team.local
cargo xtask egui --room [LINK] [--hot]       # the daemon's room in a native window, live patched

cargo run -p claudo-cosmic --features cosmic --release   # COSMIC frontend
cargo build -p claudo-egui --target wasm32-unknown-unknown
```

The COSMIC UI can be driven without a window: `crates/frontends/cosmic/src/app/tests.rs`
builds the real view on a headless renderer, sends it events, applies the messages to
`update`, and keeps widget state between frames. Use it to check UI behaviour yourself,
and its ignored `snapshots` test (`cargo test -p claudo-cosmic --features cosmic --
--ignored`) to render PNGs into `target/snapshots` and look at them.

Verify changes with the probe examples (they hit the real CLI and cost tokens, so keep
prompts tiny):

```bash
cargo run -p claudo-core --example backend_probe
cargo run -p claudo-daemon --example ws_probe     # start the daemon with CLAUDO_TOKEN=test first
cargo run -p claudo-transport --example remote_probe
```

## Gotchas that have already cost time

**The cosmic binary is a stub without its feature.** `./target/debug/claudo-cosmic` built
without `--features cosmic` prints a message and exits. Always rebuild with the feature
before running or debugging it.

**Kill stray instances.** Launching the app repeatedly leaves windows around and you end up
testing a stale binary. Check and clean up:

```bash
ps aux | grep 'target/.*claudo' | grep -v grep
```

Note that `ps` on a backgrounded shell PID shows the wrapper shell, not the app.

**One claudo per build.** Launching the binary that is already running opens a new window
in it and exits (`src/app/instance.rs`, a socket in `$XDG_RUNTIME_DIR`). Any other binary,
including one rebuilt since, runs beside it in one window and saves no window layout, so a
dev run neither reopens the user's windows nor overwrites them.

**`ps -o pcpu` is an average since process start**, not instantaneous. Sample
`/proc/<pid>/stat` deltas for real CPU numbers.

**Cosmic window transparency is intentional.** It is the main reason a native COSMIC
frontend exists. Do not "fix" it by adding an opaque background.

**Do not read credential files.** Detect login with `claude auth status --json` only.

**Pro vs Max**: the CLI reports `subscriptionType: "pro"` for Max subscribers too. This is a
known Claude Code display bug. Never gate behaviour on it; only `loggedIn` matters.

**"ultracode" is not a CLI flag.** There is no `--ultracode` or `--fast`. Do not add a
toggle that pretends otherwise.

## CLI facts worth knowing

One process per conversation, turns written to stdin as JSONL
(`{"type":"user","message":{"role":"user","content":[{"type":"text","text":"..."}]}}`):

```bash
CLAUDE_CODE_SESSION_NAME=<conversation title> \
claude -p --input-format stream-json --output-format stream-json \
  --include-partial-messages --verbose --thinking-display summarized \
  --permission-mode <default|acceptEdits|bypassPermissions> \
  --settings '{"permissions":{"ask":[...]}}' --permission-prompt-tool stdio \
  --replay-user-messages \
  [--resume <session-id>] [--model <m>] [--effort <low|medium|high|xhigh|max>]
```

Each user line carries a `uuid`, and its `content` may hold API blocks besides text:
`image` (base64), and `document` with a base64 PDF or a `text` source and a `title`. The CLI
takes a PNG of several MB as is, and the transcript keeps the blocks inline, where the loader
turns them back into files.

An `initialize` control request goes first. Its response lists the models: claudo offers the family aliases (`opus`, `sonnet`, ...) labelled with
the version each runs today (`displayName`), so a choice follows new releases.

A slash command is sent as an ordinary message (`/compact keep it short`). A local one
such as `/context` streams no text: its output is the `result` field, which the backend
passes on as the reply. The transcript records the command as `<command-name>` and
`<local-command-stdout>` user lines, `isMeta` caveats and an `isCompactSummary` summary,
which the loader turns back into what was typed, a reply and a compaction. The
`initialize` response lists every command (`commands`: `name`, `description`,
`argumentHint`) for the message box's `/` menu.

A `remote_control` control request (`enabled`, `name`) puts the session on claude.ai/code
and in the Claude app, from print mode too and in a folder never trusted; its answer
carries `session_url`, and `system` / `bridge_state` lines (`ready`, `connected`, `failed`)
follow the connection. The Remote Control setting sends it to every process.

With `promptSuggestions: true` in `initialize`, a turn the user started is followed, a
few seconds after its `result`, by `{"type":"prompt_suggestion","suggestion":...}`: the
CLI's guess at the next message, from a forked request over the cached conversation (one
more request per turn, mostly cache reads). It stays silent when the next step is not
obvious, early in a conversation, when the cache is cold, and near rate limits. The CLI
reads the option once: `set_prompt_suggestions_paused` is acknowledged but ignored behind a
feature flag (`tengu_chomp_sable`), and so is skipping turns the user did not start. So
claudo starts a process with suggestions only when its conversation is on screen
(`Command::OnScreen`) and the setting is on, treats that like a flag (a message replaces
an idle process that suggests otherwise, such as one an older build started), closes idle
processes when the setting changes, and sends the pause anyway for when it is honored. `examples/suggestion_probe`
checks it.

The Debug log setting (`crate::debug`) appends what claudo does with each agent to
`$XDG_STATE_HOME/claudo/debug/claudo.log` (spawns and replacements with their suggestion
state, what is on screen, turn ends, suggestions received) and starts each new agent with
`--debug-file` beside it. The CLI's debug log shows its `source=prompt_suggestion` request
and the forked agent's usage, but not why it dropped a guess: that goes only to telemetry.

A `get_usage` control request answers with `rate_limits.five_hour` and `.seven_day`
(`utilization` in percent, `resets_at` as RFC 3339) without a turn, so it costs no tokens;
`cli::usage` asks a short-lived process for it.

Every turn emits its own `system`/`init` and ends with its own `result`; the process then
waits for the next line. Closing stdin makes it finish the running turn and exit.
`--resume` keeps the session id, so a respawned process continues the same transcript.

`--thinking-display summarized` is not in `--help`. Without it print mode sends every
thinking block empty; with it the summary streams as `thinking_delta` and is saved in the
transcript. The model decides per turn whether to think at all, so many turns have none.
The summary arrives in one burst when the thinking block ends, so a long think streams
nothing until then; `system` / `thinking_tokens` only accompanies those deltas.

Events consumed from the JSONL stream:

| Line | Meaning |
|---|---|
| `system` / `subtype: init` | carries `session_id` |
| `stream_event` -> `content_block_delta` -> `text_delta` | assistant text |
| `stream_event` -> `content_block_delta` -> `thinking_delta` | thinking summary |
| `assistant` message, `tool_use` block | tool invoked |
| `user` message, `tool_result` block | tool returned (denials arrive here as errors) |
| `control_request` / `can_use_tool` | a call waits for approval; answered with a `control_response` |
| `command_lifecycle` | `state` `queued`/`started`/`completed` for the message with `command_uuid` |
| `user` with `isReplay` | a message starting its turn; one from another agent has `origin.name` and `origin.body`, one the user typed in the Claude app (Remote Control) or a terminal has `origin.kind: "human"`, and the client's own have no `origin` |
| `system` / `status` with `status: "compacting"` | a compaction is running |
| `system` / `compact_boundary` | it ended: `compact_metadata` `trigger` (`manual`/`auto`), `pre_tokens`, `post_tokens` |
| `user` with `isSynthetic` | the compaction's summary, as a string |
| `system` / `task_started` | a call moved to the background (`is_backgrounded`), by `tool_use_id` |
| `system` / `task_notification` | a background call ended: `status`, `summary`, `output_file`; may arrive between turns |
| `rate_limit_event` | `rate_limit_info.unifiedWindows` five-hour and seven-day `utilization` and `resetsAt` |
| `assistant` with no `parent_tool_use_id` | its `message.usage` is one request's context; the turn's last one is the context shown |
| `assistant` / `user` with a `parent_tool_use_id` | a subagent's calls and results, by the Agent call that started it; its text is not streamed |
| `system` / `api_retry` | a failed request will be retried: `attempt`, `max_retries`, `error`, `error_status` |
| `result` | turn complete; `modelUsage[*].contextWindow` for the window. Its `usage` sums every request of the turn, so it is not the context |

Parse defensively by field extraction, not strict structs, so unrelated schema changes do
not break chat.

A message sent while a turn runs that joins it at its next step is not a `user` line in
the transcript but an `attachment` line (`attachment.type: "queued_command"`, its text in
`prompt`, with the `origin` a user line would carry); the loader reads it as the user line
it stands for, in the turn it joined. A long conversation opens with its last page of
entries (`History.earlier` counts the rest, cut where a turn starts) and `LoadEarlier`
pages back through it, since all of one at once took seconds to send to another computer
and lay out.

Transcripts live at `~/.claude/projects/<encoded-cwd>/<session-id>.jsonl`. Locate one by its
`<session-id>.jsonl` filename rather than reversing the directory encoding. Relevant line
types: `user` (content is a plain string for prompts, or an array containing `tool_result`),
`assistant` (blocks `thinking`, `tool_use`, `text`), `ai-title`. Ignore the rest.

Use `--resume <session-id>` for continuation. `--continue` with `-p` can silently start a
new session. `--resume` finds a session from any folder.

**Sessions other apps started.** Claude Desktop's Code sessions and terminal ones are
transcripts in the same place, told apart by `entrypoint` (`claude-desktop`, `cli`; every
`-p` run, claudo's own included, is `sdk-cli`). They also carry `custom-title` (a title the
user gave) and `relocated` (`relocatedCwd`, the worktree the session moved into); a session
that moved leaves a copy of its transcript behind, so the newest `<session-id>.jsonl` is the
live one. claudo continues one with `--resume <id> --fork-session`, which copies the history
into a new session under the new process's folder and leaves the original untouched; until
that first turn the conversation's `session_id` is still the other app's (`imported_from`),
so nothing may delete it.

**Subagents.** An Agent call's subagent streams its calls live, in the foreground or the
background, and a background one keeps streaming after the turn that started it ended,
which the engine passes on between turns. The main transcript keeps none of them: each
subagent writes `<session-id>/subagents/agent-<id>.jsonl`, beside an `agent-<id>.meta.json`
whose `toolUseId` names the Agent call, and the loader places its calls after that call.
A subagent `SendMessage` resumes, as after a usage limit, keeps its task id and its calls
still name the Agent call, but its `task_started` and `task_notification` name the
`SendMessage` call; claudo puts them on the Agent call, which `toolUseId` names after a
restart too, so the subagent shows running again where it was.

**A forked slash command streams nothing while it runs.** A skill with `context: fork`, such
as `/code-review` in an older process (see below), starts with `system` / `task_started` (`task_type: "local_agent"`, no
`tool_use_id`) and ends with `task_notification`; only then does the CLI replay the
subagent's messages (`parent_tool_use_id: "forked-command-<name>"`), send the turn's `init`
and its `result`. The subagent writes its transcript live to
`<session-id>/subagents/agent-<task_id>.jsonl`, which the engine follows for the calls in
the meantime, dropping the replayed ones by call id. The main transcript keeps only the
prompt and a `system` / `local_command` line with the result.

**Code reviews.** Every process starts with `CLAUDE_CODE_REPORT_FINDINGS=1`, which is not
documented. With it, `/code-review` runs in the conversation rather than forked, and hands
its findings over in a `ReportFindings` call: each with `short_summary` (at most 60
characters), `category` (`correctness`, `reuse`, `test-coverage`, ...; a low effort review
gives none) and `verdict` (`CONFIRMED`, `PLAUSIBLE`), and `outcome` when reported again
after `--fix`. The CLI refuses a call that breaks the schema, such as a longer title, and the
reviewer calls again, so `cli::reported_review` becomes a `Review` only once its result is
not an error, live and from the transcript, and the call itself is never shown. A
`correctness` or `security` finding is a bug, which COSMIC lists first.
`examples/review_probe` checks it.

Without the variable, as in a process an older build started, the forked subagent answers
with a JSON array of findings, which the CLI writes into its result as markdown:
`13 findings, most severe first:`, then items like ``1. `src/a.rs:12`: summary``, each with
`Failure scenario: ...` indented under it, and any text the reviewer wrote before; it drops
every field but the file, line, summary and failure scenario. `cli::review` reads that list
back into a `Review`, live and from the transcript; text it cannot read stays a plain reply.

**Approvals go through the control protocol on stdin.** Each process starts with
`--settings '{"permissions":{"ask":[...]}}'` (the `ASK_RULES` in `cli.rs`: `gh pr create`,
`gh issue create` and GitHub MCP's create tools) and `--permission-prompt-tool stdio`. The CLI
then sends `{"type":"control_request","request":{"subtype":"can_use_tool",...}}` for every
call that would prompt and waits for a `control_response`. Ask rules hold in every mode,
`bypassPermissions` included. Only requests with `decision_reason_type: "rule"` reach the user
as `ApprovalRequested`, and `"subcommandResults"` ones, which the CLI sends for a compound
command like `cd x && gh issue create`, when a part of the command matches a rule; the rest are denied with the message the CLI used before, so Safe mode
behaves as it always did. Without `--permission-prompt-tool stdio` the CLI denies on its own
and sends nothing; no `initialize` handshake is needed. claudo answers "Allow always" itself:
the scope (the rule matched, or the exact call when something else may have asked) is saved
on the conversation and given to each process it spawns, which then allows it without asking,
since an allow rule cannot override an ask rule.

**Usage comes from the user's subscription pool**, the same quota as interactive Claude Code.
Each turn carries agent overhead (roughly 6-12k cache creation tokens on a fresh session).
Keep test prompts small.

## Toolkit notes

**egui 0.36** differs from older examples: implement `fn ui(&mut self, ui: &mut egui::Ui, ...)`
rather than `update`; `CentralPanel::show` takes a `&mut Ui`; panels are `egui::Panel::bottom`
/ `left` / `top` with `default_size`, not `TopBottomPanel`/`SidePanel`; use
`ui.selectable_label` rather than a `SelectableLabel` struct. Multiline newline insertion is
controlled by `TextEdit::return_key`, which is how Enter sends and Shift+Enter inserts a
newline.

**Selectable text**: iced's text and markdown widgets cannot be selected, so COSMIC
transcripts draw their text with `Selectable` (`src/app/selectable.rs`), a rich-text widget
on cosmic-text's hit testing and highlight runs, and render markdown through its `Viewer`.
New transcript text should go through it too, or it cannot be selected or copied, and
web addresses in it become links (`src/app/links.rs`: markdown only links them inside `<>`). It also
draws furigana (`src/app/furigana.rs`): a reply's `<ruby>` elements reach it as Unicode's
interlinear annotation characters, the only form the markdown parser keeps, and it lays out
the words alone and draws each reading over them. cosmic-text has one line height per
paragraph, so every line of a paragraph with readings is spaced for them (the paragraph is
drawn higher by half that spacing, so its first line stays level with a list number), and a copied
selection holds the words without their readings. Ruby inside code, inline or fenced, stays
as written. Tables are its own too: iced's sizes a column by what its cells measure,
and a block, which fills the width it is given, measures nothing, so claudo's fit the reply's
width and share it by each column's longest cell.

**Fonts**: egui bundles Latin glyphs only, so the Japanese font is registered as a fallback:
embedded via `include_bytes!` natively, and on the web fetched from beside the page, which
the daemon lets the browser keep for good (`Cache-Control: immutable`; everything else is
`no-cache`), so a new build does not send it again. A changed font needs a new file name. Do
not switch to loading system fonts; that breaks the web build and portability.

**The web page** builds in the `web` profile (LTO, `opt-level = "s"`), and `xtask web`
writes brotli and gzip copies beside each file, which the daemon serves to a browser that
takes them.

**libcosmic** is a git dependency pinned to a rev, optional behind the `cosmic` feature.
Keep it optional. Markdown and code highlighting come from its `markdown` and
`highlighter` features (iced's markdown widget). API notes: `cosmic::app::{Application, Core, Task, Settings, run}`,
widgets under `cosmic::widget`, and `row()`/`column()` require children so use
`Row::with_children` / `Column::with_children`. Sidebar labels need
`Wrapping::None` or they overflow their button and overlap the next row. There is no runtime
window scale factor, so zoom scales text sizes only.

**Streaming feel**: the CLI delivers text in large chunks, so both frontends reveal it
gradually with a per word fade rather than dumping each chunk. If streaming looks wrong,
check the reveal animation before suspecting the backend.

**Hot reload depends on `vendor/iced_core`.** libcosmic's iced keeps named widget states
in a thread-local, and a hot patch gets its own copy of every thread-local, so patched widgets
would not see the states the unpatched event loop stored. The vendored `iced_core` moves them
to a plain static behind its `hot` feature, which only `claudo-cosmic/hot` enables. When the
libcosmic rev changes, refresh the copy from that rev's `iced/core` and reapply the change in
`src/widget/tree.rs`. `cargo hot` only reacts to in-place writes, so `sed -i`, which replaces
the file, does not trigger a patch. New COSMIC subscriptions go through `named(...)`, not
`Subscription::run`: iced identifies a `run` subscription by its function's address, which
every patch changes, so it would restart (for the backend, mid-reply).

**Named widget state.** libcosmic gives a widget with a custom id (`widget::Id::new`) its
state back by name every frame, wherever it moved. Two traps: a container reports its
content's id, not its own, and a scrollable reports a compound one, so neither name works;
and between direct siblings libcosmic finds a moved state by name but leaves it at its old
index, so the named widget must sit below the reordered parent's direct child. Tiles do
both through `Intercept`; `src/app/tests.rs` checks a dragged tile keeps its scroll. Inside a
tile, a named widget whose index changes gets an empty state and panics ("Downcast on
stateless state") even wrapped in a container, so keep its index fixed: the message box puts
attachments after the editor, not before. A slot above it that changes widget type also
loses the editor's state, its focus included, so the label over the message box is always a
container and only its content changes.

**Several windows.** Each window has a `WindowLayout` keyed by its `window::Id`; messages
from a window's view and keys pressed in it arrive as `Message::In(window, ..)`. libcosmic
draws its header bar and frame for the main window only, so `view_window` draws them for the
others, and a context menu opens over the first window unless given `.window_id(w)`. Closing
the main window hands its role to another with `core.set_main_window_id`, which keeps
libcosmic from exiting. Bring a window forward with `raise`, never `window::gain_focus`
alone, which winit's Wayland backend leaves empty. A tile dragged past its window's edge becomes a Wayland drag and
drop (`app/tile_drag.rs`): a window learns nothing of the cursor outside it, so only the
compositor can say which window the tile was dropped on. A window cannot place itself on
Wayland either, so `app/placement.rs` watches which workspace each window is on through
COSMIC's toplevel protocols, on a Wayland connection of its own, saves it as soon as one
moves, and sends the reopened windows back. A launch leaves the main window where claudo
was launched from, with the windows that shared its workspace, and sends back only those
left apart; Update saves `restarting` in the window state first, so the new build sends
back every window. That list knows windows by title alone, so
each window is titled with its focused conversation, made unique. Where a window sits on
its workspace is the compositor's to decide and is not restored.

**Dev builds optimize dependencies** (`[profile.dev.package."*"] opt-level = 3`) because
unoptimized text shaping made the cosmic frontend feel like it had a one second delay.

## Persistent CLI processes

Each conversation has at most one live `claude` process (`core/src/live.rs`), driven by
`engine::Session`. Things to keep in mind when touching it:

- **Turns follow the CLI's message ids.** A turn belongs to the message whose
  `command_lifecycle` reports it `started`, and ends at its `result`. The CLI also starts
  turns itself, for another agent's message, and queues the client's messages behind
  them; those turns go to the `incoming` callback given at spawn, which the backend
  forwards like any other, starting with `Incoming`.
- **A message sent mid-turn joins it.** The CLI reports it `queued`, then at the turn's
  next tool result replays it and reports it `started` while the turn still runs; both
  messages end with that turn's one `result`. With no step left, it waits and starts the
  next turn. Either way the engine sends `Delivered` (`joined` or not), which the
  frontend uses to move the message from its queue into the transcript. A message sent
  while busy keeps the running process's flags, since it may join its turn.
- **A background command's end starts a turn of its own.** The CLI tells the model in
  a turn that echoes no message, so the engine opens it with a `Notice` carrying the
  CLI's summary. The transcript keeps that message as a `<task-notification>` prompt
  (`origin.kind: "task-notification"`), which the loader turns back into the notice.
- **Agents are named after their conversation's title.** That is the name other
  sessions see in `ListAgents` and message with `SendMessage`. The `initialize` request
  makes the process visible at once instead of after its first turn, and a title
  change renames a live process with the `rename_session` control request. Only a
  conversation with a live process can be messaged.
- **Flags are per process.** Profile, model and effort are command line flags, so a turn
  with different ones replaces the process with a `--resume` one. Only an idle process is
  replaced.
- **Closing means closing stdin, never killing.** An idle process exits at once; one in
  the middle of a turn finishes it first, so a dropped daemon connection does not cut
  off an agent mid-edit. Processes idle for 30 minutes are closed this way.
- **A call in the background keeps its process alive**, stdin closed or not, until it
  ends. Only that process reports its end, so one running a call in the background is
  never closed for idling nor replaced for new flags (a message keeps the flags it has).
  The transcript cannot tell whether such a call still runs, so a reopened conversation
  takes that from its process (`LiveSessions::in_background`), and one with no process of
  this claudo's shows the call as ended. After a restart the new build reports each call an
  adopted process still runs in the background (`ServerEvent::Background`), which opens its
  conversation in COSMIC, and a view whose commands still run is kept without a tile.
- **Restarting into a new build hands every process over.** Once the binary claudo runs
  from is replaced (`/proc/self/exe` reads as deleted), the sidebar offers an Update
  button beside Settings, which execs the new build in the same process, so each `claude` child keeps its
  pid and pipes. `LiveSessions::exec` holds every reader's `reading` lock, writes each
  session's state to `$XDG_RUNTIME_DIR/claudo-handover-<pid>.json` and clears FD_CLOEXEC on
  its pipes; the new build's `Backend::new` adopts them, says `Working` for turns in flight
  and asks pending approvals again. A build that cannot read the file closes the pipes
  `CLAUDO_HANDOVER_KEPT` lists, so the agents finish their turn alone. The reader reads and
  handles output only while holding `reading`, and reaps by pid with `waitpid`: without
  either, a handover loses a half-read line or leaves an adopted process unreaped.
  Messages not yet taken, queued in the CLI or waiting for another app's agent, go over
  with their text and files, and the new build shows them again (`ServerEvent::Queued`).
  `examples/handover_probe` and `restart_probe` check it on the real CLI, and
  `handover_cases_probe` a pending approval, a queued message, a background command and
  a forked command's subagent.
- **Several frontends share one backend.** The app's own window is `clients::LOCAL`, and
  claudo on another computer (`claudo-cosmic --on <host>`) is another client: everything
  that happens goes to each (`Clients::send`), an answer only to the client that asked
  (`History`, `Created`, `Status`, `Folders`, ...), and a message one client sends reaches
  the others as `Queued`, so their `Delivered` finds it. A client arriving hears what runs
  (`Backend::announce`: `Working`, approvals, queued messages, background calls), and an
  approval one answers is `Answered` for the rest. The suggestions' on-screen set is every
  client's.
- **Remote frontends come over ssh.** `transport::spawn_backend(true)` serves the backend on
  `$XDG_RUNTIME_DIR/claudo-backend.sock` (mode 0600, unless another claudo there already
  does; a dev build beside does not serve), one JSON line per `Command` in and per
  `ServerEvent` out. `claudo-cosmic --bridge` joins that socket to its stdin and stdout,
  and `transport::connect_remote` runs it with `ssh -T -o BatchMode=yes <host>`, so ssh
  brings the login and encryption. The transport asks for `Status` itself, says
  `Connection { connected }` as the link comes and goes, tries again with a backoff, and
  drops commands while it is down; COSMIC asks again for everything it shows once
  connected, holds messages in their box meanwhile, keeps its own instance socket and
  window state per host (`remote::scoped`), types the folder path rather than opening a
  picker, and Update just re-execs it. The bridge copies with a plain read and write loop:
  `io::copy`'s kernel copy between the socket and the pipe now and then held a reply back
  for good. `transport/examples/remote_probe` checks it on the real CLI.
- **One agent per conversation, whichever claudo runs it.** A process spawned for a
  conversation inherits its lock (`$XDG_RUNTIME_DIR/claudo-agents/<conversation>.lock`, an
  flock whose file holds the agent's pid) and keeps it as long as it runs, whatever becomes
  of the app that started it; the CLI does not pass it on to the commands its tools run. A
  message to a conversation whose lock another process holds, such as an agent a killed
  claudo left running or another claudo's, waits for it to end (`ServerEvent::Waiting`),
  and `Command::StopStray` ends it and what it started. While it sits idle, no turn and
  nothing in the background, the agent's app keeps `<conversation>.idle` beside the lock,
  so the waiting app says whether stopping it loses work; the next agent to take the lock
  removes one left over. Replacing an idle process for new flags waits for it to exit
  first. `examples/stray_probe` checks it on the real CLI.
- **Several claudo instances share `conversations.json`.** Each writes the whole list, so a
  save first takes in what another wrote: the conversations it added, and its version of
  each one this instance has not changed since it last read or wrote the file. Startup takes
  back any scratch conversation whose folder and transcript remain but which the list lost.
- **stderr is drained continuously**, keeping the last lines for the error message. A
  long-lived process blocks once an unread pipe fills.
- There is no cap on live processes beyond the idle timeout.

**This cuts latency, not tokens.** The Messages API is stateless, so every turn resends
the conversation plus system prompt and tool definitions regardless of process lifetime.
Prompt caching already absorbs the repeated overhead and works *across separate
invocations*, because the cache is server side and keyed on the prompt prefix. The win is
no Node startup per turn (most of the 2-3s before first token) and no re-init of config,
MCP servers and CLAUDE.md discovery. It does **not** avoid the cache TTL expiring during
slow conversations. To reduce tokens, shrink the context: fewer enabled tools, shorter
conversations, a cheaper model for throwaway turns.

The open stdin also carries approval answers and interrupts.

**Stopping a turn** writes `{"type":"control_request","request":{"subtype":"interrupt"}}`. The
turn still ends with a `result`, flagged `is_error` with `terminal_reason` `aborted_streaming`
(mid-reply) or `aborted_tools` (during a call or an approval); `core` reports any `aborted_*`
turn as a normal completion. A pending approval is withdrawn first with a
`control_cancel_request`. The process stays up for the next turn.

## Control room

The daemon is becoming a web control room over every agent herdr runs, Claude and Codex
alike; COSMIC stays the chat client. The plan lives outside the repo, with the agent that
wrote it.

- **The daemon keeps its token** in `$XDG_CONFIG_HOME/claudo/daemon-token` (mode 0600, made
  on first start; `CLAUDO_TOKEN` overrides), so the page's link survives restarts. It serves
  `CLAUDO_STATIC_DIR`, else `crates/frontends/egui/dist` when run from the repo, else the
  bundle `install-daemon` copies to `$XDG_DATA_HOME/claudo/web`. The unit keeps the PATH of
  the shell that installed it, since systemd's lacks where `claude` usually is.
- **Several computers** (`daemon/src/machines.rs`). Each daemon serves its room on
  `$XDG_RUNTIME_DIR/claudo-daemon.sock` (`Hub::serve`, mode 0600), and
  `claudo-daemon --bridge` joins that socket to stdin and stdout. A daemon reaches each
  computer in `CLAUDO_MACHINES` (ssh names, comma separated; `install-daemon --with`) by
  running the bridge over ssh, through the transport's reconnecting `connect_with`, and
  shows its room as a `Feed::machine`. Another computer hears only what this one's own
  collectors give (`Room::connect_machine`), never what came from a third, so two daemons
  that watch each other echo nothing: dibs jobs, which both see, would otherwise outlive
  their end. An `Act` on a node another computer shows goes to that computer's daemon, and
  its `Failed` back to the tab that asked.
- **The room in COSMIC** (`cosmic/src/app/room.rs`): a page, opened by Room under the sidebar,
  that links to the daemon's room socket once a window shows it (`connect_room`, the host
  `--on` names or this computer). Its agents (the cards of those waiting on the person, the
  map on a canvas in `room_map.rs`, a picked node's details) and its machines are drawn like
  the page's, from `claudo-room` (`crates/room`), the toolkit-free crate both frontends share
  for what the room shows: the agents' clusters and map layout, the machines' arrangement and
  traces, and the wording and colours of both. The canvas cannot measure text, so the map's
  captions are cut and centred by an estimate of their width.
- **The team page** (`claudo-daemon --team`): the dibs machines in `CLAUDO_TEAM_MACHINES` (all
  without it) on every address at `CLAUDO_PORT` (8790), for coworkers on the network, with no
  token. It runs the dibs collector alone over `Hub::room_only`, a room with no backend, so
  no conversation, agent or queued message of this user can reach it; it says
  `ServerEvent::LookOnly` first, and drops whatever a page sends. The page then shows the
  machines alone, without dibs's actions or keys. `cargo xtask install-team [--name N]` runs it as the
  `claudo-team` user service; with `CLAUDO_TEAM_NAME` (`N.local`) the daemon keeps
  `avahi-publish -a -R` running for that name at its current address, so the link follows
  whichever computer serves the page. An Android browser reaches neither the name nor the address
  until it is granted the Nearby devices permission.
- **Benchmarks** (`core/src/benchmarks.rs`): with `CLAUDO_BENCHMARKS` (projects, each
  `project` or `project/slug-prefix`, comma separated) and `CLAUDO_BENCHMARKS_COMMAND` (a shell
  command with `{project}` in it, printing that project's benchmarks as JSON) set, the daemon,
  team page included, runs the command for each project every 5 minutes and sends
  `ServerEvent::Benchmarks`. `install-daemon` and `install-team` keep both from the shell that
  runs them. The service behind the command is private: never name it in this repository. The page (`egui/src/benchmarks.rs`, a tab beside the machines) shows a
  table for the benchmarks that measure the same quantities (`claudo_room::benchmarks`): each
  newest value, a bar against its column's best and the change since the measurement before.
- **The whole room for apps**: the daemon also serves on `$XDG_RUNTIME_DIR/claudo-room.sock`
  (mode 0600) what a page hears, each line a `Command` in or a `ServerEvent` out, and
  `claudo-daemon --room-bridge` joins it to stdin and stdout, so `transport::connect_room`
  reaches it on this computer or over ssh, reconnecting like `--on`.
- **One hub per daemon** (`core/src/hub.rs`). Every WebSocket is a client of one headless
  `Backend`, on the thread that owns it, as the transport's clients are; a backend per
  socket ran every agent and collector once per tab. `examples/hub_probe` checks it.
- **The room** (`core/src/room.rs`) is a forest of `Node`s: agents, and what they started
  (Codex runs, subagents) under them by `parent`, clustered by `repo`. Each collector
  replaces its whole set of nodes through a `Feed`; the room merges them by id, the first
  collector to join winning a field both know, and sends clients `RoomEvent`s: a
  `Snapshot` on arrival, then only what changed. An agent's id is `session:<id>`, the id
  its transcript, board file and run folders share, so a collector that knows only that
  can add to the node.
- **herdr** (`core/src/herdr.rs`, all its shapes in that file). Newline JSON on
  `$HERDR_SOCKET_PATH`. A connection answers one request; a second `events.subscribe` on
  one connection drops it, so the collector subscribes once to the pane lifecycle and to
  each agent pane's `pane.agent_status_changed`, and subscribes again when the panes
  change. Agent names come only from `session.snapshot`, so every event reads it again,
  and with no replay cursor it is read every 15 seconds anyway. `pane.rename` emits
  nothing. `examples/room_probe` prints what the collectors see.
- **Runs** (`core/src/runs.rs`): a folder per Codex review, exploration or other run under
  `$CLAUDO_AGENT_RUNS` (default `$XDG_STATE_HOME/agent-runs`), whose `meta.json` names the
  starting agent's session (`parent.session`), so the run hangs under `session:<id>`, with
  its Codex sub-agents (`subagents[].path`) under it. Polled, and a `meta.json` is read again
  only when its time changes. A run shows while it runs or waits on its agent, and a failed
  one for 30 minutes; one that ended well leaves at once, since under its agent it reads as
  still going, except a review with a `digest.md`, which stays 12 hours as the node's
  `digest` and which the page leaves off the map and shows in its agent's details. A
  review's `doing` says when a deep round ran quick and where the Codex week stands
  (`round_depth`, `budget`). `codex-review` holds an flock on the run's `.lock` while it runs, so one
  marked running whose lock `/proc/locks` does not list was killed and is dropped; a run
  that keeps no lock is dropped once untouched for 12 hours.
  A `pin-bump` run (kind `bump`) opens its pull requests itself, so they show on its node
  (`prs`, from each of its `stages`' `url`) while open, from the same search as the transcripts'.
  A run a Claude subagent started names it (`parent.subagent`, from the
  `CLAUDE_SUBAGENT_ID` a PreToolUse hook gives a subagent's shell), so it hangs under
  `subagent:<id>|session:<id>`: a parent may list places, the most precise first, and the
  room takes the first it shows (`room.rs`), so the run falls back to its agent once the
  subagent leaves.
- **Board** (`core/src/board.rs`): `$BOARD_DIR/sessions/<session>.jsonl`, one note per line,
  the last standing, as the `note` of `session:<id>`. It joins as a collector of notes
  (`Hub::notes`), which only adds to nodes others give, since a note outlives its agent. A
  note in state `pr` gives the first pull request link in its text as `pr`. A
  note in state `waiting` asks a person for something, so the room shows its agent `Blocked`
  while herdr says it does not work: herdr calls an agent that ended its turn done. The
  note's time is its own `t`, in the writer's local time, since syncing the board between
  computers changes the files' times. Once the person writes to the agent after the note
  (`answered`, from its transcript) the note is stale and asks nothing.
- **dibs** (`core/src/dibs.rs`): `dibs --status --json --all` every 10 seconds, both
  streams in order (a machine's trouble is on stderr, under its name on stdout), unless
  `CLAUDO_DIBS=off` (`install-daemon --no-dibs`) leaves it to another computer's daemon that
  shows this one's agents, since dibs says the same from both. Each job hangs under the
  agent its holder or waiter names. dibs knows agents by herdr name, so a job's parent is
  `name:<agent>`, which the room resolves to the agent of that name, dropping jobs of
  agents it does not show (other people's). A job a Claude subagent started carries its `subagent`, so
  its parent is `subagent:<id>|name:<agent>`.
- **Transcripts** (`core/src/transcripts.rs`): a note collector giving each `session:<id>`
  its `context`, the last main request's tokens (`cli::request_context`), and `answered`,
  when the person last wrote to it (`cli::from_person`: `origin.kind` `human` on a user
  line or a queued command), read from the end of transcripts changed in the last 12 hours,
  and `prs`, the open pull requests it opened. Those are the links in the results of the
  shell calls that ran `gh pr create` (a script that only names it does not count), and
  those whose branch its `git push` or `gh pr create --head` named or a push printed, since
  `gh pr create` can fail after GitHub opened the PR. Each is read once from each
  transcript's start and then from where the last read stopped, and kept to the open ones
  the person authored, with each one's CI on its last commit (`checks`), from one GraphQL
  search (`core/src/github.rs`, every 3 minutes; `gh search prs` cannot give the checks).
  That search's whole list also goes to the pages (`ServerEvent::PullRequests`), whose
  list of pull requests shows each, with no agent when none here opened it. A run's node carries its `provider` from its `meta.json`, and so do its
  sub-agents. The same collector feeds the room each Claude subagent running now
  (`subagent:<id>` under `session:<id>`, a regular feed, since a note collector only adds to
  nodes): one from `<session>/subagents/agent-<id>.meta.json` whose transcript changed in the
  last hour, until its Agent call's result (one in the background answers "Async agent
  launched" at once) or a `<task-notification>` naming its call or task id, and again once
  its own transcript moves on after that end, as when it is sent a message, or while a
  command it left running in the background has not ended in its own transcript (its turn
  ends without waiting for one). A notification can follow a preamble of the harness's own,
  so `cli::notified_end` looks for the block anywhere in the message.
- **Machines** (a tile beside the agents on the page's Room tab, which the person drags into
  a split or tabs, `egui_tiles`, laid out as eframe keeps it, each tile zoomed on its own from
  its tab bar by drawing it on a layer egui scales, pointer included; inside it, one cell per
  machine in a grid of equal cells, which the Arrange menu on its tab bar orders, hides and
  sets the columns of, and which metrics show (disks from dibs's statvfs and quotas, never a
  walk, which reflinked trees would count twice), cards as graphs, rows or not at all, kept with
  the page's storage; each cell as tall as what it holds, the
  pane scrolling as a whole): the dibs collector also sends every
  machine's status, and why one could not answer, as `ServerEvent::Dibs`. Each cell draws its
  machine's state, its CPU, memory and cards (`meters.rs`, from the `metrics` that
  `dibs --status --metrics` adds, read in dibs's runner from `/proc`, NVML and sysfs, so
  cheap enough beside a benchmark) and its jobs, from dibstop's own items and actions
  (`dibstop-view`, from the dibs repo, egui pinned to the version dibs uses), and takes
  dibstop's keys when it was the cell last clicked. The same menu sets how often the daemon looks and which machines' metrics it asks for
  (`Command::DibsWatch`, kept in `$XDG_CONFIG_HOME/claudo/dibs-watch.json` and told to every
  page as `ServerEvent::DibsWatch`). An action a cell returns goes back as `Command::Dibs` with its
  `Call` and job label, never a command line, and the backend makes the `dibs` call again
  from those (`Action::new(..).run()`), answering `DibsAnswer` to the client that asked.
- **Actions** (`Command::Act`, protocol 2): `Focus` and `Prompt` go to herdr's `agent.focus`
  and `agent.prompt` with the agent's pane as `target`, found from the node id in a fresh
  snapshot (`herdr::act`). Only this machine's panes are reachable. A failure comes back as
  `RoomEvent::Failed` to the client that asked, not as an `Error`, which a chat would take
  for its own. herdr refuses a prompt to an agent `blocked` on an approval.
- **Quick prompts** (`core/src/quick_prompts.rs`): the messages the person sends agents often,
  from `$XDG_CONFIG_HOME/claudo/quick-prompts.json` (`label` and `text` each, written with a
  few to start from when missing, read again when it changes), sent as
  `ServerEvent::QuickPrompts` and offered as buttons under an agent's answer box. The team page
  never starts it, so the person's prompts never reach coworkers.

## Workflow

- The project is a git repo (`origin` is on GitHub). Commit at stable points
  with a clear message.
- **Never push, open a PR, or create an issue without asking first.**
- Do not force push a branch that has an open PR.
- Keep comments minimal and only where they earn their place. Do not narrate what changed
  relative to previous code.
- Do not use em dashes in comments, docs, or anything else a human reads.
- Prefer verifying with the probe examples over asserting something works.
