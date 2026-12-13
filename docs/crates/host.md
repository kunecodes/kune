# host

The host: owns projects, threads and their harness processes, persists them in SQLite, and serves [`protocol`](protocol.md) clients. No GPUI. It runs on its own thread with its own multi-threaded tokio runtime, so it can later move into a separate daemon unchanged.

Clients only ever talk to it in protocol messages, over a `Connection`. There is no separate Rust API for the UI: the in-process app and a remote client speak the same protocol.

Working so far: the handshake, project and thread CRUD, the host stream (snapshot, live events, replay on reconnect), and thread-stream subscriptions with replay from the database. Nothing runs a harness yet, so threads never get events.

## API

```rust
let host = Host::start(HostConfig { claude_path, ..HostConfig::new(identity) })?;
let conn: Connection = host.connect();
host.shutdown().await;
```

- `HostConfig { identity, db_file, worktrees_dir, claude_path }`: everything the host needs from outside. `HostConfig::new(identity)` uses `paths::host_db_file()` and `paths::worktrees_dir()` and looks `claude` up on `PATH`. The app fills it from its settings; the host never reads the `settings` crate. `identity` gives the `host_id` and `host_name` in `Welcome`, and later the Noise keys.
- `Host::start(config) -> Result<Host, HostError>`: opens the store, loads projects and threads, starts the store thread, builds the runtime, then runs the host actor on a thread named `kune-host`. Store and runtime errors come back directly. The database's parent directory must exist.
- `Host::connect() -> Connection`: a new in-process connection, served by its own task in the host runtime. Works after `shutdown` too, but the connection closes immediately.
- `Host::shutdown(self)` (async, any executor): stops the actor and its thread actors, shuts the runtime down (5 s timeout), waits for the store thread to close the database, and resolves once the host thread is done. Every open connection's `rx` then returns `None`. Dropping a `Host` also stops it, without waiting.
- `Connection { tx: mpsc::Sender<ClientMessage>, rx: mpsc::Receiver<HostMessage> }`: bounded tokio channels (256). `tokio::sync` doesn't need a tokio runtime, so GPUI's executor can use them directly. This is the in-process transport; other transports bridge onto it.
- `Store`, `StoreHandle`, `StoreError`: see [Store](#store).
- `HostError`: `Store(StoreError)`, `Runtime(io::Error)`, `Spawn(io::Error)` (host or store thread).

## Modules

| Module | Contents |
| --- | --- |
| `host` | `Host`, the host actor and `HostLog` (the host stream) |
| `connection` | `Connection`, the task serving each one, and the per-stream forwarding tasks |
| `thread` | `ThreadHandle` and the thread actor, which owns a `ThreadLog` (the thread stream) |
| `store` | `Store` over `rusqlite`, and `StoreHandle` |
| `git` | `git::run(cwd, args)` |
| `harness` | The `Harness` trait, `harness::all(&config)` |
| `harness::claude_code` | `ClaudeCode` |

Only `git` and `harness` are public modules; the rest is re-exported at the root as needed.

## Host actor

- Its inbox is an unbounded `mpsc`, shared by `Host` and every connection task. Messages: `Request { command, reply }` (`oneshot`), `SubscribeHost { since, reply }`, `SubscribeThread { thread_id, since, reply }`, `Shutdown`.
- Owns the `StoreHandle`, the harnesses, the `HostLog`, and a `ThreadHandle` per thread that has been subscribed to. Requests are handled one at a time.
- On `Shutdown` it stops every thread actor and waits for them, then the runtime shuts down, which drops the connection tasks.

### Commands

Each command writes to the store first and only then emits its host event, so no client sees a change a crash would lose. A failed write answers `Internal` and emits nothing.

| Command | Behavior |
| --- | --- |
| `CreateProject { root, name }` | `root` must be an existing directory (`InvalidRequest`) and not already a project (`InvalidState`). `name` defaults to the directory's name. Emits `ProjectAdded`, replies `Project` |
| `RemoveProject { project_id }` | Stops the project's thread actors, deletes the project (cascading to its threads, sessions and events), emits `ProjectRemoved`, replies `Ok` |
| `CreateThread { project_id, harness, title }` | The project must exist (`NotFound`) and the harness must be known (`InvalidRequest`). `title` defaults to `New thread`; no worktree yet. Emits `ThreadCreated`, replies `Thread` |
| `RenameThread { thread_id, title }` | `title` is trimmed and must not be empty. Emits `ThreadUpdated`, replies `Thread` |
| `ArchiveThread { thread_id, archived }` | Emits `ThreadUpdated`, replies `Thread` |
| `ListHarnesses` | Each harness's `info()` |
| `SendMessage`, `Interrupt`, `StopThread`, `ResolveApproval` | `Unsupported` for now |
| `Unknown` | `Unsupported` |

Missing projects and threads are `NotFound`.

### Host stream

The host stream isn't logged: projects and threads are stored as current rows, and the stream is small enough that a subscriber can always get a snapshot.

- `HostState` is loaded from the store at start. Threads that were `Running` or `AwaitingApproval` load as `Idle`, since nothing survives a restart.
- `HostLog::emit` assigns the next `Seq`, applies the event, keeps it in a buffer of the 256 most recent events, and broadcasts it (`broadcast`, capacity 1024).
- `subscribe(since)`: `since` equal to the current `Seq` replays nothing; a `since` the buffer still covers replays from it; anything else (including `None`) gets a snapshot. The receiver is created in the same step, so nothing falls between the catch-up and the live events.
- Each run starts its `Seq` at the current Unix time in microseconds. Every run's `Seq`s are higher than the last run's, so a `since` from before a restart never matches and gets a snapshot.

## Threads

- `ThreadHandle::spawn(thread_id, store)` starts a thread actor in the host runtime; the host spawns one the first time a thread is subscribed to, and respawns it if it has stopped. The actor loads its `ThreadLog` first; if that fails, it logs the error and exits, and the subscription gets nothing.
- `ThreadLog::load` replays the thread's stored events through the shared reducer (`ThreadState::apply`). There are no snapshot rows; add them only if loading gets slow.
- `ThreadLog::emit(event)` is the write path for every thread event, in this order:
  1. Assign the next `Seq`.
  2. Write the event to `thread_events`.
  3. Apply it to the `ThreadState`.
  4. Broadcast it (capacity 1024).

  If the write fails, nothing changes and the error is returned. A client never sees an event a crash would lose.
- `ThreadLog::delta(delta)` applies a delta and broadcasts it only if it changed something. Deltas are never written.
- `subscribe(since)`: a snapshot while any item is in progress (replay can't rebuild streamed text, and a lagging subscriber may have missed deltas). Otherwise `since` equal to the current `Seq` replays nothing, an older `since` replays the events after it from the store, and `None` or a `since` ahead of the thread gets a snapshot. A failed replay falls back to a snapshot.
- `emit` and `delta` have no callers yet; harness sessions will use them.

## Connections

Each connection task follows the protocol's handshake and subscription rules:

1. The first message must be `Hello`. Anything else gets `Rejected` (`InvalidRequest`) and the connection closes; an incompatible major version gets `Rejected` (`VersionMismatch`, from `ProtocolVersion::check`). Otherwise the host answers `Welcome` with `ProtocolVersion::CURRENT`, the identity's ID and name, and the crate version.
2. `Request`: each runs in its own task, so a slow command doesn't hold up pings or events. Responses can arrive out of order, and before or after the events the command caused; they carry the request's ID.
3. `Subscribe { stream, since }` starts a forwarding task for that stream, replacing any earlier one for the same stream. It sends the snapshot or replay, then live events (and deltas, for threads). If it falls more than the broadcast buffer behind, it resubscribes with `since` set to the last event it sent. `Unsubscribe` stops the task. A subscription to an unknown thread sends nothing.
4. `Ping` gets `Pong`. A second `Hello` and `Unknown` are ignored.

The task ends when the client drops its `tx` or the host stops, and aborts its forwarding tasks. Forwarding tasks also end when the client's `rx` is dropped.

## Store

One SQLite file (`host.db`) for everything.

- `Store::open(path)` / `open_in_memory()`: sets `busy_timeout` 5 s, `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, then migrates.
- Migrations are the `MIGRATIONS` SQL list in `store.rs`; `PRAGMA user_version` is how many have been applied. Each runs in its own transaction. Only append.
- Tables (all `STRICT`; IDs are hyphenated UUID text; rows are the protocol types as JSON):

  | Table | Columns |
  | --- | --- |
  | `projects` | `id` PK, `json` |
  | `threads` | `id` PK, `project_id` → `projects` (cascade), `json` |
  | `sessions` | `id` PK, `thread_id` → `threads` (cascade), `json` |
  | `thread_events` | `thread_id` → `threads` (cascade), `seq`, `json`, `at` (unix ms); PK `(thread_id, seq)`, `WITHOUT ROWID` |

- Methods: `projects()`, `put_project`, `delete_project`, `threads()`, `put_thread`, `sessions(thread_id)`, `put_session`, `append_event(thread_id, seq, &event, at)` (fails if `seq` is taken: events are never overwritten), `events_after(thread_id, since)`, `load_thread(thread_id) -> ThreadState`, `schema_version()`. `put_*` are upserts; lists come back in insertion order.
- `StoreHandle::spawn(store) -> io::Result<(StoreHandle, JoinHandle)>` moves the store onto a thread named `kune-store`, since `rusqlite` blocks. `call(|store| …).await` runs a closure there and returns its result; jobs run one at a time in the order sent, and it works on any executor. The thread exits once every handle is dropped.
- `StoreError`: `Sqlite`, `Json`, `TooNew { found, supported }` (the database comes from a newer build), `Corrupt { thread_id, reason }` (a thread's events aren't contiguous), `Closed` (the store thread is gone).

## Git

`git::run(cwd, args) -> Result<String, GitError>` runs `git` from `PATH` in `cwd` and returns trimmed stdout. The process is killed if the future is dropped. `GitError`: `Spawn(io::Error)`, `Failed { args, stderr }` for a non-zero exit.

## Harnesses

- `Harness: Send + Sync`: `id() -> HarnessId`, `name()`, `binary() -> Option<&Path>` (the resolved executable, `None` if not installed) and a provided `info() -> HarnessInfo` (`available` is `binary().is_some()`, `version` is `None` for now).
- `ClaudeCode::new(path)`: resolves `path`, or `claude` on `PATH`, with `which` at construction.

## Tests

- `store.rs`: migrations, upserts, cascading deletes, event replay, gaps, sessions, `StoreHandle`.
- `thread.rs`: `ThreadLog` emit/reload, replay after `since`, snapshots while an item is in progress (including delta text).
- `tests/host.rs` drives a real `Host` through `Connection`s: the handshake and both rejections, requests and pings, snapshot then live host events, persistence across restarts (an old `since` gets a snapshot), replay from the recent buffer on reconnect, project removal, command validation, a thread snapshot, and shutdown.

## Dependencies

[`protocol`](protocol.md), [`identity`](identity.md), [`paths`](paths.md), `tokio` (`rt-multi-thread`, `process`, `sync`, `io-util`, `time`, `macros`), `rusqlite` (`bundled`), `which`, `tracing`, `thiserror`, `serde`, `serde_json`. Dev: `tempfile`.
