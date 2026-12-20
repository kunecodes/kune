# host

Owns projects, threads and their harness sessions, and serves [`protocol`](protocol.md) clients. No GPUI. Runs on its own thread and tokio runtime so it can move into a daemon unchanged. Clients, the in-process app included, only talk to it in protocol messages; what isn't a command (harness paths, identity) can't be reached remotely.

## State

- `Shared` locks `Core` (store, `HostState`, event broadcast, harnesses, thread owners). It blocks on SQLite, so use `Shared::with`.
- Order of a change, under the lock: store first, then `Core::emit`. No client may see a change a crash would lose.
- Harness status is in memory only and checked again after a restart.
- `unread` is set when a turn ends, except on threads agents started: those report to their agent. Marking, muting and hiding leave `updated_at` alone, or lists would reorder.
- `policy::check` names every `Command`, so a new one doesn't compile until it's decided for remote callers. Remote may do everything but sign harnesses in: OAuth ends in a browser on the host's machine.
- `From<HostError> for ProtocolError` is the only place host errors cross into the protocol.

## Store

- Rows are protocol types as JSON. Add a real column only for keys, foreign keys or ordering. New fields need `#[serde(default)]` or `Option`, not a migration.
- Migrations are append-only; never edit a shipped one.
- A hidden project (`HideProject`) and its threads stay in the store but out of `HostState`; `CreateProject` in the same folder brings them back.

## Threads

- One owner task per thread (`thread.rs`), alive as long as the thread. It's the only writer of the thread's events; everything goes through its loop.
- Events are numbered, stored, applied, then broadcast. Deltas are never stored, are merged for 16 ms, and are flushed before any event, snapshot or replay so text never arrives twice. With an item streaming, subscribers get a snapshot, not a replay.
- Input goes to the harness with `try_send`: waiting on it while it waits for us to read would hang both.
- Sessions stay up between turns. A new model, effort, fast mode, `suggest` or compaction point restarts the session on the next message; access applies live.
- Approvals are resolved by the harness (`ApprovalResolved`), never by the owner, except Kune's own (`Ask`).
- An idle compaction (`compact_idle`) runs as a turn while the thread still counts as idle, so nothing notifies, and leaves out the `/compact` nobody sent. One try per cache expiry, or a failing one would repeat forever.
- Retries: a `thread_id` or `message_id` the host already has is answered as done.
- `Interrupt` with `take_back`: the host decides when the turn ends, not when asked, so an answer that arrives in between keeps the message.
- `StopThread` replies once the session has ended; one that ignores `Stop` is dropped after `stop_grace`.
- Subagent output is cut to 16 KiB per call: a snapshot holds them all and must fit one frame.
- Sessions are started early while a message is written (`warm.rs`), since agents take seconds to come up. They live outside the thread's events until used: at most 3, 5 minutes each.

## Files, branches, attachments

- Paths are relative to a `FileRoot`; what they lead to, through symlinks too, must stay inside it. Deleting means the host's trash.
- Branch switches happen in the project folder itself, so every thread in it moves along; refused while one works there.
- Linux watches each listed folder (inotify); elsewhere one recursive watch.
- Attachments, shown and generated images are copied into `attachments_dir`; clients can only read files in there. Nothing is cleaned up yet.

## Worktrees

- `worktrees.rs` makes, renames and removes them one at a time, under `worktree_lock`: names are looked up before they're taken, and a retried `CreateThread` must wait for the first.
- Where they go and the options for threads agents start are host config (`set_worktrees`), so a remote client can't choose a path.
- Deleting loses ignored files only: one with uncommitted changes, on no branch, or used by another thread stays, and branches always do. It's moved aside first, which fails as a whole on Windows while a program runs in it.
- A missing folder is brought back from its branch before an agent starts there, at the same path: agents find their sessions by folder. So new ones never get a known thread's path.
- Renaming a branch leaves the folder's name, since the agent is running in it. Not once it's pushed, or the agent switched away.

## Harnesses

`harness.rs` is the interface: sessions over channels, one-off `generate`, and the CLI itself (check, sign in and out, update). Adapters make turn and item IDs and never send session events. `harness/process.rs` drives a child process through an I/O-free `Protocol`. Every command needs `CREATE_NO_WINDOW` and `kill_on_drop`. `harness/timing.rs` logs where a session's time goes.

### Claude Code

One `claude -p` stream-json process per session.

- Undocumented flags: `--permission-prompt-tool stdio` (approvals as `can_use_tool` requests), `--thinking-display summarized` (newer models send empty thinking otherwise), `rewind_conversation` (for `Forget`).
- `--permission-mode` is always passed, so a user's default can't skip approvals. `AskUserQuestion` asks in every mode, bypass included.
- The MCP token goes in a private temp file, never on the command line. `CLAUDECODE` is removed from the environment.
- A `/name` only runs when it starts the text, so text goes before the list of attachments.
- A steered message is echoed (`isReplay`) when Claude takes it in; its item waits for that. Steers left at the `result` become the next turn.
- The context window is only known from the first `result` on. `post_tokens` of a compaction leaves out the system prompt and tools, so the next call's prompt replaces it.
- It compacts 33k tokens short of its auto-compact window, so the window passed is that much past the point picked.
- How long the prompt cache lasts is only in calls that add to it; ones that only read it renew it for as long.
- The latest version comes from the release channel `claude update` follows (`autoUpdatesChannel`).
- Suggestions need `CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=true`, or Claude may leave them out.

### Codex

One `codex app-server` per session: JSON-RPC lines without the `"jsonrpc"` field.

- App-servers starting together race for Codex's SQLite and the loser exits, so every start holds `cli::starting()` until `initialize` is answered.
- Answer every server request (`-32601` if unknown): an unanswered one hangs the turn.
- Turn settings stick, so every `turn/start` carries all of them; else full access would outlast a switch away.
- Short of full access it runs in the user's own sandbox. On Windows that's another user, so `git` there fails with "dubious ownership"; left alone on purpose. Full access isn't `never`, which would refuse MCP elicitations.
- Auto-compaction can't be turned off: the limit is capped at 90% of the model's window.
- It refuses `turn/interrupt` before `turn/started`, and interrupting leaves commands running, so they're terminated too.
- The app-server runs no slash commands; `codex/commands.rs` maps `/compact`, `/review` and `/init`.
- Questions come as async agent messages whose turn doesn't wait, so their approvals outlast the turn and late answers start a new one.
- Each subagent is a Codex thread on the same connection, with a nested `Parser`.
- Models come from `model/list` (they differ by plan). Its input count includes cached tokens, so they're subtracted.
- Generated pictures are megabytes: they go to the host as `GeneratedImage`, never in an event.
- Tool calls take Claude Code's shapes so the timeline reads both the same way.

## Kune's MCP server

`mcp_backend.rs` answers the [`mcp`](mcp.md) tools; each session gets a token, revoked when it ends.

- A thread an agent starts works in its caller's folder, worktree included, unless it gets its own.
- Delegation goes one level deep: threads an agent started can't start others. It asks on the caller's approval card unless at full access. Agents can only stop threads they started.
- `show_image` only reads from the thread's folder. On Windows, network paths are refused before the file system sees them (looking signs the user in there). SVGs linking to other images are refused: GPUI would open those paths on the viewer's device.
- `request_secret` always asks, full access included. The value goes to a file only this user can read and nowhere else: no event, log or database. The session owns the file. Codex's Windows sandbox user can't read it, so such commands run outside the sandbox.

## Tests

- Need `git` on `PATH`. `tests/claude_code.rs` and `tests/codex.rs` are their own fake CLIs (`harness = false`).
- Parser tests replay recordings in `tests/fixtures`; `scripts/record-codex.ts` makes Codex's.
- `cargo test -p host -- --ignored` runs the real CLIs and costs a few tokens.
- TLS uses rustls on `ring`: aws-lc-rs needs CMake and NASM on Windows.
