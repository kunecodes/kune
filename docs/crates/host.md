# host

The host: will own projects, threads and their harness processes, and serves [`protocol`](protocol.md) clients. No GPUI. It runs on its own thread with its own multi-threaded tokio runtime, so it can later move into a separate daemon unchanged.

Clients only ever talk to it in protocol messages, over a `Connection`. There is no separate Rust API for the UI: the in-process app and a remote client speak the same protocol.

Stripped back to a skeleton on 2026-12-13 to be rebuilt one feature at a time. Working so far: startup, shutdown, in-process connections, the handshake, pings, the SQLite store, projects (`CreateProject`, `RemoveProject`), thread records (`CreateThread`, `RenameThread`, `ArchiveThread`; no sessions or worktrees), the host stream, and the `Harness` session interface with a `FakeHarness` (not used by the host yet). Other requests answer `Unsupported`, and a thread subscription gets an empty snapshot.

## API

```rust
let host = Host::start(HostConfig::new(identity, paths::host_db_file()))?;
let conn: Connection = host.connect();
host.shutdown().await;
```

- `HostConfig { identity, db_path }`: everything the host needs from outside. The app fills it; the host never reads the `settings` crate. `identity` gives the `host_id` and `host_name` in `Welcome`; `db_path` is the SQLite file (its directory must exist).
- `Host::start(config) -> Result<Host, HostError>`: opens the store, loads the projects, builds the runtime and runs it on a thread named `kune-host` until shutdown.
- `Host::connect() -> Connection`: a new in-process connection, served by its own task in the host runtime. After `shutdown` the connection closes immediately.
- `Host::shutdown(&self)` (async, any executor; only the first call waits): shuts the runtime down (5 s timeout), which drops every connection task, checkpoints the store's WAL, and resolves once the host thread is done. Every open connection's `rx` then returns `None`. Dropping a `Host` also stops it, without waiting.
- `Connection { tx: mpsc::Sender<ClientMessage>, rx: mpsc::Receiver<HostMessage> }`: bounded tokio channels (256). `tokio::sync` doesn't need a tokio runtime, so GPUI's executor can use them directly. This is the in-process transport; other transports bridge onto it.
- `HostError` → `ErrorCode`: `Unsupported` → `Unsupported`; `InvalidRequest` → `InvalidRequest`; `InvalidState` → `InvalidState`; `NotFound` → `NotFound`; `Store`, `Stopped`, `Runtime`, `Spawn` → `Internal`. `From<HostError> for ProtocolError` is the only place host errors cross into the protocol. `Internal` failures of a request are logged with their source chain.

## State

`Shared` (`shared.rs`) is an `Arc<Mutex<Core>>`. `Core` holds the `Store`, the in-memory `HostState` (projects and threads, loaded from the store at start) and a `broadcast::Sender<HostEvent>` (capacity 256).

- `Shared::with(f)` runs `f(&mut Core)` on `spawn_blocking`, since it may touch SQLite. It returns `Stopped` if the runtime is shutting down and re-raises panics.
- A command changes things in this order, all under the lock: write to the store, then `Core::emit(event)`, which applies the event to `HostState` and broadcasts it. So no client sees a change a crash would lose.
- `Core::subscribe()` returns the `HostState` snapshot and a new broadcast receiver together, under the same lock, so the receiver gets exactly the events after the snapshot.

## Commands

- `CreateProject { root, name }`: `root` must be an absolute path to a directory, or the error is `InvalidRequest`. Projects don't have to be git repos. If `root` is inside a git work tree, the project gets the repo root from `git rev-parse --show-toplevel`. Otherwise (no repo, git not installed, or git failing) the project gets `root` itself. The root always has native separators (git prints `C:/…` on Windows). The name is the trimmed `name`, or the root's folder name if that's empty or missing. A root that's already a project is `InvalidState`. On success: stored, `ProjectAdded`, and `Reply::Project`.
- `RemoveProject { project_id }`: `NotFound` if it doesn't exist. Otherwise it's deleted, then `ProjectRemoved`, then `Reply::Ok`.
- `CreateThread { project_id, harness, title, worktree }`: `NotFound` if the project doesn't exist; `worktree: true` is `Unsupported` for now. The harness isn't checked yet (there's no harness registry). The thread gets the trimmed `title` or `DEFAULT_THREAD_TITLE`, `Idle`, not archived, no worktree, and `created_at = updated_at = now`. Then it's stored, `ThreadCreated`, and `Reply::Thread`.
- `RenameThread { thread_id, title }`: an empty title (after trimming) is `InvalidRequest`. `ArchiveThread { thread_id, archived }` sets the flag. For both, an unknown thread is `NotFound`. A real change bumps `updated_at`, is stored, sends `ThreadUpdated`, and replies `Reply::Thread`. A no-op (same title, already in that state) replies with the thread unchanged and sends nothing.
- `RemoveProject` also deletes the project's threads (`ON DELETE CASCADE`). Clients drop them on `ProjectRemoved` through the shared reducer, so there are no separate `ThreadRemoved` events.
- Anything else: `Unsupported`.

`git.rs`: `run(cwd, args)` (trimmed stdout, or `GitError::Failed { args, stderr }`) and `toplevel(path)`. It uses `tokio::process` with `kill_on_drop`, and `CREATE_NO_WINDOW` on Windows so no console window flashes.

## Harnesses

`harness.rs` is the interface between the host and an agent CLI. It covers the session only; nothing in the host starts sessions yet.

- `trait Harness: Send + Sync + 'static`: `info() -> HarnessInfo`, `start(StartOptions) -> Result<HarnessSession, HarnessError>`. `start` is called inside the host runtime, so an adapter can `tokio::spawn` its tasks. Sessions talk over channels rather than async methods, so `dyn Harness` works without `async-trait`.
- `StartOptions { session_id, thread_id, cwd, resume, model }`. `resume` is the harness's own session ID of an earlier session (from `SessionInfo`), to continue it.
- `HarnessSession { input: Sender<HarnessInput>, output: Receiver<HarnessOutput> }` is the host's end; `SessionIo` is the adapter's. `HarnessSession::pair()` makes both, with bounded channels (16 in, 256 out).
- `HarnessInput`: `UserMessage(Vec<ContentBlock>)`, `ResolveApproval { approval_id, decision }`, `Interrupt`, `Stop`. `Stop` ends the session with `Exited(Stopped)`. Dropping `input` also ends it, without an `Exited`.
- `HarnessOutput`:
  - `Event(ThreadEvent)`: finished protocol events. The adapter makes the `TurnId`s and `ItemId`s, including the user's message item at the start of a turn. Never `SessionStarted` / `SessionEnded`, which belong to the host. The host will only number, store and broadcast these events, so local and relayed clients see exactly what the harness produced.
  - `Delta(ThreadDelta)`: streaming text and tool output for an in-progress item.
  - `SessionInfo { harness_session_id, model }`: `None` fields are unchanged.
  - `Exited(EndReason)`: the last output of a session.
- `HarnessError`: `NotInstalled(name)`, `Spawn { name, source }`.

`FakeHarness` (id `fake`, name `Fake`), for tests. Each `UserMessage` plays one turn:

1. `TurnStarted`
2. the user's message as `ItemCompleted`
3. an assistant message: `ItemStarted`, one `Text` delta per word, then `ItemCompleted`
4. `TurnCompleted` (`Completed`, 1 input and 1 output token)

The reply is `FakeHarness::DEFAULT_REPLY` ("Done.") or the text given to `with_reply`. It ignores `Interrupt` and `ResolveApproval`. `Stop` exits as `Stopped`.

## Store

`Store` is the host's SQLite database (`rusqlite`, bundled), at `HostConfig::db_path`. It blocks, so the host only uses it through `Shared::with`.

- Rows are the protocol types stored as JSON blobs: `id TEXT PRIMARY KEY` and `json TEXT NOT NULL CHECK (json_valid(json))`, in `STRICT` tables. A real column exists only for something SQL has to work with (keys, foreign keys, ordering), never just to mirror a field. So adding a field to a protocol type needs no migration, as long as it's `#[serde(default)]` or `Option`.
- `Store::open(path)` / `open_in_memory()` turn on WAL, `synchronous = NORMAL`, `foreign_keys` and a 5 s busy timeout, then migrate.
- Migrations are the SQL strings in `store/migrations.rs`. `PRAGMA user_version` counts how many have run. Each one runs in its own transaction together with its version bump, so a failed migration leaves the schema at the last good version. A database newer than the build fails with `StoreError::TooNew`. Only ever append; never edit a migration that has shipped.
- Projects: `projects()` returns them in insertion order, `project(id) -> Option`, `put_project` upserts by ID (a replaced project keeps its place in the order), and `delete_project(id) -> bool` returns whether the project existed.
- Threads: `threads()` returns them in insertion order, `thread(id) -> Option`, and `put_thread` upserts by ID. The `threads` table has a real `project_id` column for its foreign key, which cascades on project delete, so a thread can't be stored without its project.
- `checkpoint()` folds the WAL into the database file (`TRUNCATE`). Dropping the store closes it.
- `StoreError`: `Sqlite`, `Json` (a stored row doesn't deserialize), `TooNew { found, supported }`.

Schema: v1 `projects`; v2 `threads` (+ index on `project_id`).

## Modules

| Module | Contents |
| --- | --- |
| `config` | `HostConfig` |
| `host` | `Host`: `start`, `connect`, `shutdown` |
| `connection` | `Connection`, the handshake, and the task serving each client |
| `shared` | `Core`, `Shared`: store + `HostState` + event broadcast behind one lock |
| `commands` | `handle(command)`: project commands |
| `git` | `run`, `toplevel` |
| `harness` | `Harness`, `StartOptions`, `HarnessSession` / `SessionIo`, `HarnessInput` / `HarnessOutput`, `HarnessError`; `harness/fake.rs`: `FakeHarness` |
| `error` | `HostError` and its mapping to `ProtocolError` |
| `store` | `Store`, `StoreError`; `store/migrations.rs` holds the schema |

## Connections

1. The first message must be `Hello`. Anything else gets `Rejected` (`InvalidRequest`) and the connection closes; an incompatible major version gets `Rejected` (`VersionMismatch`, from `ProtocolVersion::check`). Otherwise the host answers `Welcome` with `ProtocolVersion::CURRENT`, the identity's ID and name, and the crate version.
2. Each `Request` runs in its own task, so a slow one (git) doesn't hold up the connection. Its `Response` and the events it causes can arrive in either order.
3. `Subscribe { stream: Host }` sends a `HostSnapshot`, then forwards every `HostEvent`. Subscribing again sends a new snapshot and replaces the old subscription. If the connection falls more than 256 events behind, it sends a fresh snapshot instead of the missed events. `Unsubscribe { stream: Host }` stops the events. `Subscribe { stream: Thread }` sends an empty `ThreadSnapshot` (`ThreadState::new`) if the thread exists, and nothing otherwise: threads have no events yet, so there's nothing to replay or forward.
4. `Ping` gets `Pong`. A second `Hello` and `Unknown` are ignored.

The task ends when the client drops its `tx` or the host stops.

## Tests

`tests/host.rs` drives a real `Host` (on a temp dir) through `Connection`s:

- the handshake and both rejections; pings; an unimplemented request answering `Unsupported`
- the empty first snapshot
- `CreateProject` from a subdirectory getting the repo root and the folder name, reaching every subscriber, and showing up in a later subscriber's snapshot
- a trimmed custom name
- a folder outside a repo becoming its own root, and so does a folder nested inside it
- refusing a missing path, a relative path, a second project in the same repo, and the same plain folder twice
- `RemoveProject`, then `NotFound` for a removed or unknown project
- `CreateThread`: the defaults, trimmed and blank titles, reaching every subscriber; refusing an unknown project and `worktree: true`
- a thread subscription getting an empty snapshot, and an unknown thread's getting nothing
- `RenameThread` / `ArchiveThread`: the update event, no-ops sending nothing, an empty title, unknown threads
- removing a project removing its threads, also after a restart
- `Unsubscribe` stopping events
- projects and threads surviving a restart
- shutdown closing connections

Unit tests:

- `store`: migrating once and reopening, rejecting a newer schema, a failed migration rolling back to the last good version, project upsert / order / lookup / delete, thread upsert / lookup, a thread needing its project, project delete cascading to threads, the `json_valid` check, unreadable rows coming back as `Json` errors, `checkpoint` truncating the WAL.
- `git`: `toplevel` from a subdirectory (native separators), failing outside a repo.
- `harness::fake`: two turns through the session interface reducing into a `ThreadState` (items, deltas, usage); `Stop` exiting as `Stopped`; dropping `input` ending the session; `info`.

Tests need `git` on `PATH`.

## Dependencies

[`protocol`](protocol.md), [`identity`](identity.md), `rusqlite` (`bundled`), `serde`, `serde_json`, `tokio` (`rt-multi-thread`, `sync`, `macros`, `process`), `tracing`, `thiserror`. Dev: `tempfile`, `tokio` (`time`).
