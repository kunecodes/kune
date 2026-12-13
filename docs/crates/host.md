# host

The host: owns projects, threads and their harness processes, persists them in SQLite, and serves [`protocol`](protocol.md) clients. No GPUI. It runs on its own thread with its own multi-threaded tokio runtime, so it can later move into a separate daemon unchanged.

Clients only ever talk to it in protocol messages, over a `Connection`. There is no separate Rust API for the UI: the in-process app and a remote client speak the same protocol.

Working so far: the handshake, project and thread CRUD with git worktrees, the host stream (snapshot, live events, replay on reconnect), thread-stream subscriptions with replay from the database, and harness sessions behind the channel-based `Harness` trait: `ClaudeCode`, and `FakeHarness` for tests.

## API

```rust
let host = Host::start(HostConfig { claude_path, ..HostConfig::new(identity) })?;
let conn: Connection = host.connect();
host.shutdown().await;
```

- `HostConfig { identity, db_file, worktrees_dir, claude_path, harnesses }`: everything the host needs from outside. `HostConfig::new(identity)` uses `paths::host_db_file()` and `paths::worktrees_dir()`, looks `claude` up on `PATH`, and adds no harnesses. `harnesses: Vec<Arc<dyn Harness>>` are added to the built-in ones (only `ClaudeCode` so far); one with a built-in's ID replaces it. Tests register a `FakeHarness` here. The app fills it from its settings; the host never reads the `settings` crate. `identity` gives the `host_id` and `host_name` in `Welcome`, and later the Noise keys.
- `Host::start(config) -> Result<Host, HostError>`: opens the store, loads projects and threads, starts the store thread, builds the runtime, then runs the host actor on a thread named `kune-host`. Store and runtime errors come back directly. The database's parent directory must exist.
- `Host::connect() -> Connection`: a new in-process connection, served by its own task in the host runtime. Works after `shutdown` too, but the connection closes immediately.
- `Host::shutdown(&self)` (async, any executor; `&self` so an `Arc<Host>` can be stopped, and only the first call waits): stops the actor and its thread actors (each stops its session gracefully and writes its `SessionEnded`), shuts the runtime down (5 s timeout), waits for the store thread to checkpoint and close the database, and resolves once the host thread is done. Every open connection's `rx` then returns `None`. Dropping a `Host` also stops it, without waiting.
- `Connection { tx: mpsc::Sender<ClientMessage>, rx: mpsc::Receiver<HostMessage> }`: bounded tokio channels (256). `tokio::sync` doesn't need a tokio runtime, so GPUI's executor can use them directly. This is the in-process transport; other transports bridge onto it.
- `Store`, `StoreHandle`, `StoreError`: see [Store](#store).
- `HostError`: everything that can fail in the host, for `Host::start` and for commands; see [Errors](#errors).

## Modules

| Module | Contents |
| --- | --- |
| `config` | `HostConfig` |
| `host` | `Host`: startup, restart recovery (`recover`), `connect`, `shutdown` |
| `host::actor` | `HostMsg`, `HostSender`, and the `HostActor` loop: routing, thread actors, status updates |
| `host::commands` | The commands the host actor handles itself |
| `host::log` | `HostLog`, the host stream |
| `thread` | `ThreadHandle`, `ThreadCommand` (with `ThreadCommand::route`), `ThreadSpec`, `ThreadEnv` |
| `thread::actor` | The thread actor loop, sessions, `status_of` |
| `thread::log` | `ThreadLog`, the thread stream |
| `subscription` | `CatchUp`, `Subscription` (`HostSubscription`, `ThreadSubscription`), `ThreadUpdate` |
| `connection` | `Connection`, the handshake, and the task serving each client |
| `connection::forward` | The per-stream forwarding tasks |
| `error` | `HostError` and its mapping to `ProtocolError` |
| `store` | `Store` over `rusqlite`, `StoreError` |
| `store::handle` | `StoreHandle` |
| `store::migrations` | `MIGRATIONS` |
| `git` | `git::run(cwd, args)` and the worktree helpers |
| `harness` | The `Harness` trait, its session types, and the registry |
| `harness::claude_code` | `ClaudeCode`; `process` runs the CLI, `parser` and `wire` are pure |
| `harness::fake` | `FakeHarness`, `FakeStep` |
| `test_support` | Fixtures shared by the unit tests (`cfg(test)`) |

Only `git` and `harness` are public modules; the rest is re-exported at the root as needed.

## Host actor

- Its inbox is an unbounded `mpsc`, shared by `Host`, every connection task and every thread actor. Messages: `Request { command, reply }` (`oneshot`), `SubscribeHost { since, reply }`, `SubscribeThread { thread_id, since, reply }`, `ThreadStatus { thread_id, status }` and `ThreadIdle { thread_id, generation }` (from thread actors), `Shutdown`.
- Owns the `HostState` (in the `HostLog`), the `StoreHandle`, the harness registry, and a map from thread ID to the `ThreadHandle` of each active thread. Messages are handled one at a time.
- Routes each command: thread commands (`SendMessage`, `Interrupt`, `StopThread`, `ResolveApproval`) go to the thread's actor, starting it if needed, with the reply `oneshot` passed along so the actor answers directly and a slow command doesn't hold up the host. The host checks first that the thread exists (`NotFound`) and that a `SendMessage` isn't to an archived thread (`InvalidState`). It handles every other command itself.
- `ThreadStatus`: if the status differs from the thread's, saves the thread with it and emits `ThreadUpdated`, which updates the sidebar.
- `ThreadIdle`: drops the actor's handle if its `generation` is still current (a newer actor for the same thread ignores an old one's message).
- On `Shutdown` it closes every thread actor's inbox at once and waits for all of them, so sessions stop in parallel, then the runtime shuts down, which drops the connection tasks.

### Commands

Each command writes to the store first and only then emits its host event, so no client sees a change a crash would lose. A failed write answers `Internal` and emits nothing.

| Command | Behavior |
| --- | --- |
| `CreateProject { root, name }` | `root` must be an existing directory inside a git repo (`InvalidRequest`); `git rev-parse --show-toplevel` finds the repo, and its root becomes the project's `root`, so a subdirectory adds the whole repo. That root must not already be a project (`InvalidState`). `name` defaults to the root folder's name. Emits `ProjectAdded`, replies `Project` |
| `RemoveProject { project_id }` | Stops the project's thread actors, removes the worktrees of its unarchived threads (best effort, see [Worktrees](#worktrees)), deletes the project (cascading to its threads, sessions and events), emits `ProjectRemoved`, replies `Ok` |
| `CreateThread { project_id, harness, title, worktree }` | The project must exist (`NotFound`) and the harness must be known (`InvalidRequest`). `title` defaults to `New thread`. With `worktree`, creates the thread's worktree first; if git fails (e.g. a repo with no commits) it answers `InvalidState` with git's message and creates nothing. Without it, the thread runs in the project folder. Emits `ThreadCreated`, replies `Thread` |
| `RenameThread { thread_id, title }` | `title` is trimmed and must not be empty. Emits `ThreadUpdated`, replies `Thread` |
| `ArchiveThread { thread_id, archived }` | No change if it already has that value. Otherwise stops the thread's actor (and so its session), then removes (archiving) or restores (unarchiving) the thread's worktree, if it has one; if git refuses, answers `InvalidState` and nothing changes. Emits `ThreadUpdated`, replies `Thread` |
| `ListHarnesses` | Each harness's `info()` |
| `SendMessage`, `Interrupt`, `StopThread`, `ResolveApproval` | Routed to the thread's actor (see [Threads](#threads)) |
| `Unknown` | `Unsupported` |

Missing projects and threads are `NotFound`.

### Host stream

The host stream isn't logged: projects and threads are stored as current rows, and the stream is small enough that a subscriber can always get a snapshot.

- **Restarts**: before loading, `Host::start` runs `Store::end_open_sessions`: a session without `ended_at` (only an unclean stop leaves one) is saved as `Stopped` and gets a `SessionEnded { Stopped }` appended to its thread's log. Threads with such a session, or still marked `Running` or `AwaitingApproval`, are set back to `Idle` and saved. Then `HostState` is loaded from the store.
- Nothing restarts on its own. A thread's next `SendMessage` starts a new session with `resume` set to the last `harness_session_id` (for Claude Code, `--resume <id>`).
- `HostLog::emit` assigns the next `Seq`, applies the event, keeps it in a buffer of the 256 most recent events, and broadcasts it (`broadcast`, capacity 1024).
- `subscribe(since)` returns a `Subscription`: a `CatchUp` and the live receiver. `since` equal to the current `Seq` replays nothing; a `since` the buffer still covers replays from it; anything else (including `None`) gets a snapshot. The receiver is created in the same step, so nothing falls between the catch-up and the live events.
- Each run starts its `Seq` at the current Unix time in microseconds. Every run's `Seq`s are higher than the last run's, so a `since` from before a restart never matches and gets a snapshot.

## Threads

A thread actor is a tokio task per active thread. It owns the thread's `ThreadLog` (the `ThreadState`, whose `seq` gives the next `Seq`, and the broadcast channel for subscribers) and the running harness session, if any.

- `ThreadHandle::spawn(spec, generation, env)` starts one in the host runtime. The host starts it when the thread is subscribed to or sent a command, and restarts it if it has stopped. `generation` is a counter the host increments per spawn. `ThreadSpec` carries the thread ID, the status the host currently shows, the thread's harness (`None` if the host has no harness with that ID), and the `cwd`: the worktree, or the project folder. `ThreadEnv` holds the `StoreHandle`, a `HostSender` back to the host actor, and the idle timeout (60 s).
- On start, the actor loads its `ThreadLog`; sessions cut off by an unclean stop were already ended when the host started. If loading fails, it logs the error and exits, and whatever was waiting on it gets nothing.
- The loop handles messages and the session's output in one `select!`. Messages: `Subscribe { since, reply }` and `Command { command, reply }`. Subscribing goes through the message loop, so the snapshot (or replay) and the subscriber's registration happen in one step.
- Commands, each answering `Ok` once handed to the session:
  - `SendMessage`: `InvalidState` while a turn is running. Starts a session if none is running, then sends `UserMessage`.
  - `Interrupt`: `InvalidState` unless a session is running a turn. Sends `Interrupt`.
  - `Stop`: sends `Stop` if a session is running; otherwise does nothing.
  - `ResolveApproval`: `NotFound` unless the approval is pending. Sends `ResolveApproval`.
- **Starting a session**: `Harness::start` with a new `SessionId`, the `cwd`, and `resume` set to the newest `harness_session_id` among the thread's sessions. The actor saves the session row and emits `SessionStarted`. An unavailable or uninstalled harness answers `InvalidState`, an unimplemented one `Unsupported`, and a failed spawn `Internal`.
- **Session output**: `Event` is emitted as is; `Delta` goes to `ThreadLog::delta`; `SessionInfo` sets the session's `harness_session_id` and `model` (each when present) and, if either changed, saves the session row and re-emits it as `SessionStarted` (the reducer replaces the earlier copy); `Exited(reason)` saves the session's end and emits `SessionEnded`. An output channel that closes without `Exited` ends the session as `Crashed`. A failed write is logged.
- **Stopping**: when the host drops the handle (idle, archive, project removal, shutdown), the actor sends `Stop` to a running session and records its output until it exits; after 5 s it records the session as `Stopped` anyway. So a clean host shutdown leaves sessions `Stopped`; only a crash leaves them open, and the next start ends them as `Stopped` too.
- **Status**: after each event the actor works out the thread's status (`status_of`): `AwaitingApproval` if approvals are pending, else `Running` if a turn is active, else `Errored` if the last session crashed, else `Idle`. Approvals come first because they happen during a turn and would never show otherwise. When the status changes, it sends `ThreadStatus` to the host actor.
- **Idle shutdown**: after the idle timeout with no messages, no subscribers and no running session, the actor sends `ThreadIdle` once. The host drops the handle; the actor handles anything already queued and exits when its inbox closes. A subscriber that arrived in that window sees its stream close and resubscribes, which starts a new actor.
- `ThreadLog::load` replays the thread's stored events through the shared reducer (`ThreadState::apply`). There are no snapshot rows; add them only if loading gets slow.
- `ThreadLog::emit(event)` is the write path for every thread event, in this order:
  1. Assign the next `Seq`.
  2. Write the event to `thread_events`.
  3. Apply it to the `ThreadState`.
  4. Broadcast it (capacity 1024).

  If the write fails, nothing changes and the error is returned. A client never sees an event a crash would lose.
- `ThreadLog::delta(delta)` applies a delta and broadcasts it only if it changed something. Deltas are never written.
- `subscribe(since)`: a snapshot while any item is in progress (replay can't rebuild streamed text, and a lagging subscriber may have missed deltas). Otherwise `since` equal to the current `Seq` replays nothing, an older `since` replays the events after it from the store, and `None` or a `since` ahead of the thread gets a snapshot. A failed replay falls back to a snapshot.
- The actor's `emit` wraps `ThreadLog::emit` and then updates the status; every event goes through it.

## Connections

Each connection task follows the protocol's handshake and subscription rules:

1. The first message must be `Hello`. Anything else gets `Rejected` (`InvalidRequest`) and the connection closes; an incompatible major version gets `Rejected` (`VersionMismatch`, from `ProtocolVersion::check`). Otherwise the host answers `Welcome` with `ProtocolVersion::CURRENT`, the identity's ID and name, and the crate version.
2. `Request`: each runs in its own task, so a slow command doesn't hold up pings or events. The command's `HostError` becomes a `ProtocolError` here, the only place errors cross into the protocol. Responses can arrive out of order, and before or after the events the command caused; they carry the request's ID.
3. `Subscribe { stream, since }` starts a forwarding task for that stream, replacing any earlier one for the same stream. It sends the snapshot or replay, then live events (and deltas, for threads). If it falls more than the broadcast buffer behind (`Lagged`), it sends a fresh snapshot instead of failing. If a thread's actor stops (idle shutdown), it resubscribes with `since` set to the last event it sent, which starts a new actor and replays anything missed. `Unsubscribe` stops the task. A subscription to an unknown or removed thread sends nothing and ends.
4. `Ping` gets `Pong`. A second `Hello` and `Unknown` are ignored.

The task ends when the client drops its `tx` or the host stops, and aborts its forwarding tasks. Forwarding tasks also end when the client's `rx` is dropped.

## Errors

`HostError` (a `thiserror` enum in `error.rs`) is what the host actor, thread actors and `Host::start` fail with. Commands return `Result<Reply, HostError>` all the way to the connection, which converts with `From<HostError> for ProtocolError`:

| `HostError` | `ErrorCode` | Message |
| --- | --- | --- |
| `InvalidRequest(msg)` | `InvalidRequest` | `msg` |
| `NotARepo { path, source }` (git failed on a path that isn't in a repo) | `InvalidRequest` | `<path> is not a git repository` |
| `NotFound(what)` | `NotFound` | `<what> not found` |
| `InvalidState(msg)` | `InvalidState` | `msg` |
| `Git(GitError::Failed)` | `InvalidState` | `git: <stderr>` |
| `Harness(NotInstalled)` | `InvalidState` | `<name> is not installed` |
| `Unsupported(msg)` (e.g. `Command::Unknown`) | `Unsupported` | `msg` |
| `Harness(Unsupported)` | `Unsupported` | its message |
| `Store(_)` | `Internal` | `failed to access the host database` |
| `Git(GitError::Spawn)`, `Harness(Spawn)` | `Internal` | `failed to run git`, `failed to start <name>` |
| `Stopped` (the host stopped, or the actor went away before answering) | `Internal` | `the host stopped before answering` |
| `Runtime(io::Error)`, `Spawn(io::Error)` (from `Host::start` only) | `Internal` | their message |

`HostError::code()` gives the code without converting. `Internal` errors are logged at error level with their whole source chain when converted; the client gets only the summary, so database and OS details stay on the host.

## Store

One SQLite file (`host.db`) for everything.

- `Store::open(path)` / `open_in_memory()`: sets `busy_timeout` 5 s, `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, then migrates.
- Migrations are the `MIGRATIONS` SQL list in `store/migrations.rs`; `PRAGMA user_version` is how many have been applied. Each runs in its own transaction. Only append.
- Tables (all `STRICT`; IDs are hyphenated UUID text; rows are the protocol types as JSON):

  | Table | Columns |
  | --- | --- |
  | `projects` | `id` PK, `json` |
  | `threads` | `id` PK, `project_id` → `projects` (cascade), `json` |
  | `sessions` | `id` PK, `thread_id` → `threads` (cascade), `json` |
  | `thread_events` | `thread_id` → `threads` (cascade), `seq`, `json`, `at` (unix ms); PK `(thread_id, seq)`, `WITHOUT ROWID` |

- Methods: `projects()`, `put_project`, `delete_project`, `threads()`, `put_thread`, `sessions(thread_id)`, `put_session`, `append_event(thread_id, seq, &event, at)` (fails if `seq` is taken: events are never overwritten), `events_after(thread_id, since)`, `load_thread(thread_id) -> ThreadState`, `end_open_sessions(at) -> Vec<ThreadId>` (see [Host stream](#host-stream)), `close()` (checkpoints the WAL with `TRUNCATE`, then closes), `schema_version()`. `put_*` are upserts; lists come back in insertion order.
- `StoreHandle::spawn(store) -> io::Result<(StoreHandle, JoinHandle)>` moves the store onto a thread named `kune-store`, since `rusqlite` blocks. `call(|store| …).await` runs a closure there and returns its result; jobs run one at a time in the order sent, and it works on any executor. The thread exits once every handle is dropped, closing the store on the way out (errors are logged).
- `StoreError`: `Sqlite`, `Json`, `TooNew { found, supported }` (the database comes from a newer build), `Corrupt { thread_id, gap }` (a thread's events aren't contiguous; the `Gap` is its source), `Closed` (the store thread is gone).

## Git

The host runs the `git` CLI through `tokio::process` rather than `git2` or `gix`, so the user's config, hooks and credentials just work.

- `git::run(cwd, args) -> Result<String, GitError>` runs `git` from `PATH` in `cwd` and returns trimmed stdout. The process is killed if the future is dropped.
- `git::toplevel(path) -> Result<PathBuf, GitError>`: `git rev-parse --show-toplevel`, the root of the work tree containing `path`.
- `git::add_worktree(repo, path, branch)`: `git worktree add -b <branch> <path> HEAD`. Git creates missing parent directories.
- `git::restore_worktree(repo, path, branch)`: `git worktree add <path> <branch>`, for a branch that already exists.
- `git::remove_worktree(repo, path)`: `git worktree remove <path>`, keeping the branch. Never forced, so git refuses if the worktree has modified or untracked files. If the directory is already gone, runs `git worktree prune` instead.
- `GitError`: `Spawn(io::Error)` (git couldn't run), `Failed { args, stderr }` for a non-zero exit. Commands wrap it in `HostError::Git`, except `CreateProject`'s repo check, which becomes `NotARepo`; see [Errors](#errors).

### Worktrees

- A thread created with `worktree: true` gets `git worktree add -b kune/<short-id> <worktrees_dir>/<project-id>/<thread-id> HEAD`, run in the project root, and `Thread::worktree` records the path and branch. `<short-id>` is the last 8 hex digits of the thread ID: the random end of the UUIDv7, since its start is a timestamp that threads created close together share.
- Worktrees live outside the repo, in `HostConfig::worktrees_dir` (`paths::worktrees_dir()`), so the repo doesn't fill up with directories that need gitignoring. Directories use IDs rather than names, which can repeat or change.
- If saving the new thread fails, its worktree is removed again (the branch stays).
- Archiving removes the worktree and keeps the branch; `Thread::worktree` keeps the path and branch, and unarchiving checks the branch out there again. A worktree with uncommitted work blocks archiving rather than being forced.
- Removing a project removes each unarchived thread's worktree, then the empty `<worktrees_dir>/<project-id>` directory. This is best effort: a worktree git refuses to remove is logged and left on disk with its changes, and the project is removed anyway.
- Branches are never deleted; cleanup comes later.

## Harnesses

Sessions talk over channels instead of async methods, so `dyn Harness` works without `async-trait`.

```rust
pub trait Harness: Send + Sync + 'static {
    fn info(&self) -> HarnessInfo;  // id, name, available, version
    fn start(&self, opts: StartOptions) -> Result<HarnessSession, HarnessError>;
}
```

- `start` is called inside the host runtime, so an adapter can `tokio::spawn` its tasks. The host finds a thread's harness by `info().id`.
- `StartOptions { session_id, thread_id, cwd, resume, model }`. `resume` is the harness's own ID of an earlier session to continue.
- `HarnessSession { input: mpsc::Sender<HarnessInput>, output: mpsc::Receiver<HarnessOutput> }`. Dropping `input` asks the adapter to shut down. `HarnessSession::pair()` returns one along with the adapter's end, `SessionIo { input, output }` (buffers of 16 inputs and 256 outputs); adapters return the session and keep the `SessionIo`.
- `HarnessInput`: `UserMessage(Vec<ContentBlock>)`, `ResolveApproval { approval_id, decision }`, `Interrupt`, `Stop`.
- `HarnessOutput`: `Event(ThreadEvent)`, `Delta(ThreadDelta)`, `SessionInfo { harness_session_id, model }` (both `Option`; `None` leaves the field as is), `Exited(EndReason)` (always the last output).
- The adapter makes the `TurnId`s and `ItemId`s and sends finished protocol events: turns, items (including the user's message), approvals and their resolution. The thread actor only numbers, stores and broadcasts them. Session lifecycle is the actor's: it emits `SessionStarted` and turns `Exited` into `SessionEnded`.
- `HarnessError`: `NotInstalled(name)`, `Spawn { name, source }`, `Unsupported(message)`.

### ClaudeCode

One long-running `claude -p` process per session, talking `stream-json` over stdin and stdout. `claude_code.rs` is the harness and builds the command; `claude_code/process.rs` runs the process (stdin writes, stdout lines, the stderr tail, stopping); `claude_code/parser.rs` turns its output into protocol events and Kune's inputs into stdin lines, with no I/O; `claude_code/wire.rs` has the line types.

- `ClaudeCode::new(path)` resolves `path` (`HostConfig::claude_path`), or `claude` on `PATH`, with `which`. A background thread runs `claude --version` and `info().version` shows its first word once it's in. `info()` is available if the binary was found; `start` answers `NotInstalled` without it.
- Launch, in the thread's `cwd`:

  ```
  claude -p --input-format stream-json --output-format stream-json --verbose
         --include-partial-messages --permission-prompts host --permission-prompt-tool stdio
         --permission-mode manual
         (--session-id <kune session id> | --resume <harness_session_id>) [--model <model>]
  ```

  `--permission-prompt-tool stdio` is undocumented but required: without it the CLI denies prompts by itself (a `system/permission_denied` line) instead of asking. `--permission-mode manual` is forced for now, so a user's default mode (such as `bypassPermissions`) doesn't skip Kune's approvals; choosing a mode comes later. A new session uses its Kune `SessionId` (a UUIDv7) as the Claude session ID; `--resume` keeps the ID it was given. Either way the adapter reports it as `SessionInfo` before anything else, so it's saved even if the process dies.
- Each user message is one stdin line: `{"type":"user","message":{"role":"user","content":[…]}}`. Text maps to text blocks, images to base64 image blocks, and `FileRef` to an `@path` text block.
- Mapping stdout (lines that don't parse or that Kune doesn't use are logged at debug and skipped; unknown variants deserialize to `Other`):

  | Claude output | Kune output |
  | --- | --- |
  | `system`/`init` (repeated every turn) | `SessionInfo` with whichever of `session_id` and `model` changed |
  | `stream_event` `message_start` | remembers the API message ID |
  | `stream_event` `content_block_start` (text, thinking) | `ItemStarted` (`AssistantMessage` / `Reasoning`, in progress) |
  | `stream_event` `content_block_delta` (text, thinking) | `Delta::Text` for that block's item |
  | `assistant` text / thinking | `ItemCompleted` on the streamed item; an `assistant` line with an `error` field (an API error) becomes an `Error` item |
  | `assistant` tool_use | `ItemStarted` for a `ToolCall` |
  | `user` tool_result | `ItemCompleted` for the tool call with its output, `Failed` if `is_error` |
  | `result` | `TurnCompleted` with usage, cost and outcome |
  | `control_request` `can_use_tool` | `ApprovalRequested`, linked to the tool call's item |
  | `control_cancel_request` | `ApprovalResolved` (`Deny`) for that request |
  | other `control_request`s | an error `control_response` on stdin, so the CLI doesn't wait |

- Item IDs: streamed blocks are keyed by (API message ID, block index). Each `assistant` line carries one block of its message, in order, so the parser counts blocks per message to find the index and lands the final text on the item its deltas went to. Thinking arrives redacted (empty text), so `Reasoning` items are usually empty.
- Turns: `UserMessage` writes the line and emits `TurnStarted` plus the user's message as a completed item. If Claude speaks without a turn, one is started. Output with a `parent_tool_use_id` (subagents) is skipped; the `Task` call's result carries the outcome.
- `result`: the outcome is `Completed` for a successful result, else `Interrupted` if Kune interrupted the turn, else `Failed`. Items still open become `Interrupted` (or `Failed`), and approvals still pending are resolved as `Deny`. Usage maps `input_tokens`, `output_tokens`, `cache_read_input_tokens` and `cache_creation_input_tokens`. `total_cost_usd` is cumulative for the Claude session, across `--resume` too, so each turn stores the difference from the previous result; a process's first baseline is `total_cost_usd` minus the `costUSD`s in `model_usage_since_last_result`.
- Approvals: the answer is a `control_response` on stdin, `{"type":"control_response","response":{"subtype":"success","request_id":…,"response":…}}` where the inner response is `{"behavior":"allow","updatedInput":<input>}` for `Allow`; the same plus `updatedPermissions` (the request's `addRules` suggestions with `destination: "session"`) for `AllowForSession`; and `{"behavior":"deny","message":…}` for `Deny`. The approval's title is `<tool>: <summary>` and its detail the request's `description`.
- `Interrupt` (only during a turn): `{"type":"control_request","request_id":"kune_<n>","request":{"subtype":"interrupt"}}`. The CLI acks it, cancels a pending permission request with `control_cancel_request`, and ends the turn with an `error_during_execution` result.
- `Stop` (or dropping `input`): closes stdin and keeps passing on output until the process exits; after 2 s it's killed. The session ends `Stopped`. A process that exits on its own ends `Completed` with code 0 and `Crashed { code, message }` otherwise, where the message is the last 20 lines of stderr. Stderr is also logged at debug.
- Tool kinds: `Bash` → `Shell`, `Read` → `Read`, `Edit`/`MultiEdit` → `Edit`, `Write` → `Write`, `Grep`/`Glob` → `Search`, `WebFetch` → `Fetch`, `Task`/`Agent` → `Task`, anything else → `Other`. Titles are the command's first line, the file path, the pattern, the URL, the query or the task description, falling back to the tool name.
- Fixtures: `tests/fixtures/claude_code/<case>.jsonl` is real stdout from Claude Code 2.1.345 and `<case>.stdin.jsonl` what was sent, for `plain`, `tool_call`, `approval` (allow, deny, allow for session), `interrupt`, `interrupt_approval`, `error` (an unknown model) and `resume`. Personal paths and the init line's tool, skill and plugin lists were trimmed; the shapes are untouched. Re-record them when the CLI's output changes.

### FakeHarness

A harness that plays scripted turns, public so integration tests can register it through `HostConfig::harnesses`. Most session tests run against it.

- `FakeHarness::new()`, ID `FakeHarness::id()` (`"fake"`), always available.
- `push_turn(steps)` appends a turn to a script shared by every session. Each `UserMessage` plays the next turn, or replies `DEFAULT_REPLY` once the script runs out.
- A turn sends `TurnStarted` and the user's message as a completed item, plays its steps, then `TurnCompleted` (`Completed`, 1 input and 1 output token).
- `FakeStep`:
  - `Text(text)`: an assistant message, one `Text` delta per word.
  - `ToolCall { name, input, output }`: the output comes as one `ToolOutput` delta.
  - `Approval { title }`: requests an approval and waits for the decision, then sends `ApprovalResolved`. An interrupt denies it and ends the turn as `Interrupted`.
  - `Hang`: waits for an interrupt (the turn ends as `Interrupted`).
  - `SessionId(id)`: sends `SessionInfo` with that `harness_session_id`.
  - `Crash { code }`: exits with `Crashed { code }`.
- `Stop` exits with `Stopped`, at any point.
- `starts()` and `inputs()` return every `StartOptions` and `HarnessInput` received, for assertions.

## Tests

- `error.rs`: `HostError` to `ProtocolError` codes and messages, and internal errors hiding their cause.
- `store.rs`: migrations, upserts, cascading deletes, event replay, events coming back in `Seq` order per thread whatever the insert order (numerically, with a `since` cut), gaps, sessions, ending open sessions as `Stopped`, closing checkpointing the WAL. `store/handle.rs`: `StoreHandle`.
- `thread/log.rs`: `ThreadLog` emit/reload, replay after `since`, snapshots while an item is in progress (including delta text). `thread/actor.rs`: `status_of` through a session's life, status changes reaching the host, idle actors asking to stop only without subscribers, commands refused without a session, a fake session's events and session row being recorded.
- `harness/fake.rs`: a scripted turn's output order, approvals, interrupts and stop.
- `harness/claude_code/parser/tests.rs`: each fixture (loaded with the `fixture!` macro) produces an expected list of events (as short labels like `started tool Bash` or `turn_completed Interrupted`, runs of deltas folded into one). The replay sends the recorded user messages, approval answers and interrupts, and checks that every stdin line Kune writes matches the recording and that the events rebuild a settled `ThreadState` (streamed text on the right items, tool results, approval links, outcomes, per-turn cost including after a resume, error items); also skipped lines, refused control requests, tool kinds and titles.
- `git.rs`: `run` in a directory, `toplevel` from a subdirectory, adding/removing/restoring a worktree (the branch survives), a dirty worktree refusing removal, pruning a deleted worktree, failures.
- `tests/common/` holds the helpers shared by the integration tests: starting a host with a `FakeHarness`, git repos, connecting, requests and subscriptions.
- `tests/host.rs` drives a real `Host` through `Connection`s (projects are fresh repos with one commit): the handshake and both rejections, requests and pings, snapshot then live host events, a subdirectory adding its repo's root, worktree threads (path, branch, checkout), archiving and unarchiving, uncommitted work blocking archive, worktrees needing a commit, persistence across restarts (an old `since` gets a snapshot), replay from the recent buffer on reconnect, project removal cleaning up worktrees, command validation, a thread snapshot, thread commands reaching the thread's actor, a crash's open session ending as `Stopped` with its thread `Idle` and nothing started until the next message resumes it, and shutdown.
- `tests/claude_code.rs` (Unix) runs `ClaudeCode` against a shell script standing in for `claude` that replays fixture turns: the launch arguments, working directory and stdin, the version, stopping, killing a process that ignores stdin, exiting `Completed` or `Crashed` with stderr, and a thread saving its Claude session ID and model and resuming it after a restart. An ignored test talks to the real CLI: `cargo test -p host --test claude_code -- --ignored`.
- `tests/sessions.rs` runs sessions end to end against `FakeHarness`. A `Follower` applies a thread stream the way a client would and fails on any skipped or repeated `Seq`; with it: subscribers joining before, mid-stream and mid-turn all end with exactly the host's state, a `since` subscription replays only the missed events (no snapshot, and nothing when already current), and a subscriber that stops reading during a 5000-delta turn gets a fresh snapshot and catches up. Also: a turn whose events and deltas rebuild exactly the host's snapshot on the client, resuming the harness session ID, worktree threads running in their worktree, approvals, interrupts and refusing a second turn, a crash leaving the thread `Errored` until the next session, shutdown stopping two running sessions cleanly, and archiving stopping the session first.

## Test CLI

`examples/cli.rs` is a REPL for using the engine before there's a UI:

```
cargo run -p host --example cli -- [--fake] [--worktree] [--new]
```

It starts a `Host` with the app's data directory (`KUNE_HOME` overrides it), connects, finds or adds the current directory's repo as a project, and reopens the newest unarchived thread titled `CLI` with the same harness (Claude Code, or the `FakeHarness` with `--fake`) and worktree setting (`--worktree`), or creates one; `--new` always creates one. It subscribes to the thread and prints its history from the snapshot, so a reopened thread shows what was said before, and the next message resumes the same harness conversation. Each line typed is sent as a message; streamed text, thinking, tool calls with a few lines of output, approvals, errors and each turn's outcome, tokens and cost are printed as they arrive. Commands: `/approve`, `/approve session`, `/deny` (the newest pending approval), `/interrupt`, `/help`, `/quit` (shuts the host down cleanly). Logs go through `logging` (`KUNE_LOG=warn` quiets stderr in debug builds).

## Dependencies

[`protocol`](protocol.md), [`identity`](identity.md), [`paths`](paths.md), `tokio` (`rt-multi-thread`, `process`, `sync`, `io-util`, `time`, `macros`), `rusqlite` (`bundled`), `which`, `tracing`, `thiserror`, `serde`, `serde_json`. Dev: `tempfile`, and `anyhow` and [`logging`](logging.md) for the CLI.
