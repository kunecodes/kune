# host

The host: will own projects, threads and their harness processes, and serves [`protocol`](protocol.md) clients. No GPUI. It runs on its own thread with its own multi-threaded tokio runtime, so it can later move into a separate daemon unchanged.

Clients only ever talk to it in protocol messages, over a `Connection`. There is no separate Rust API for the UI: the in-process app and a remote client speak the same protocol.

Stripped back to a skeleton on 2026-12-13 to be rebuilt one feature at a time. Working so far: startup, shutdown, in-process connections, the handshake, pings, the SQLite store, projects (`CreateProject`, `RemoveProject`), and the host stream. Other requests answer `Unsupported`, and thread subscriptions get nothing.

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

`Shared` (`shared.rs`) is an `Arc<Mutex<Core>>`. `Core` holds the `Store`, the in-memory `HostState` (loaded from the store at start; threads are empty for now) and a `broadcast::Sender<HostEvent>` (capacity 256).

- `Shared::with(f)` runs `f(&mut Core)` on `spawn_blocking`, since it may touch SQLite. It returns `Stopped` if the runtime is shutting down and re-raises panics.
- A command changes things in this order, all under the lock: write to the store, then `Core::emit(event)`, which applies the event to `HostState` and broadcasts it. So no client sees a change a crash would lose.
- `Core::subscribe()` returns the `HostState` snapshot and a new broadcast receiver together, under the same lock, so the receiver gets exactly the events after the snapshot.

## Commands

- `CreateProject { root, name }`: `root` must be an absolute path to a directory, or the error is `InvalidRequest`. Projects don't have to be git repos. If `root` is inside a git work tree, the project gets the repo root from `git rev-parse --show-toplevel`. Otherwise (no repo, git not installed, or git failing) the project gets `root` itself. The root always has native separators (git prints `C:/…` on Windows). The name is the trimmed `name`, or the root's folder name if that's empty or missing. A root that's already a project is `InvalidState`. On success: stored, `ProjectAdded`, and `Reply::Project`.
- `RemoveProject { project_id }`: `NotFound` if it doesn't exist. Otherwise it's deleted, then `ProjectRemoved`, then `Reply::Ok`.
- Anything else: `Unsupported`.

`git.rs`: `run(cwd, args)` (trimmed stdout, or `GitError::Failed { args, stderr }`) and `toplevel(path)`. It uses `tokio::process` with `kill_on_drop`, and `CREATE_NO_WINDOW` on Windows so no console window flashes.

## Store

`Store` is the host's SQLite database (`rusqlite`, bundled), at `HostConfig::db_path`. It blocks, so the host only uses it through `Shared::with`.

- Rows are the protocol types stored as JSON blobs: `id TEXT PRIMARY KEY` and `json TEXT NOT NULL CHECK (json_valid(json))`, in `STRICT` tables. A real column exists only for something SQL has to work with (keys, foreign keys, ordering), never just to mirror a field. So adding a field to a protocol type needs no migration, as long as it's `#[serde(default)]` or `Option`.
- `Store::open(path)` / `open_in_memory()` turn on WAL, `synchronous = NORMAL`, `foreign_keys` and a 5 s busy timeout, then migrate.
- Migrations are the SQL strings in `store/migrations.rs`. `PRAGMA user_version` counts how many have run. Each one runs in its own transaction together with its version bump, so a failed migration leaves the schema at the last good version. A database newer than the build fails with `StoreError::TooNew`. Only ever append; never edit a migration that has shipped.
- Projects: `projects()` returns them in insertion order, `project(id) -> Option`, `put_project` upserts by ID (a replaced project keeps its place in the order), and `delete_project(id) -> bool` returns whether the project existed.
- `checkpoint()` folds the WAL into the database file (`TRUNCATE`). Dropping the store closes it.
- `StoreError`: `Sqlite`, `Json` (a stored row doesn't deserialize), `TooNew { found, supported }`.

Schema v1: `projects`.

## Modules

| Module | Contents |
| --- | --- |
| `config` | `HostConfig` |
| `host` | `Host`: `start`, `connect`, `shutdown` |
| `connection` | `Connection`, the handshake, and the task serving each client |
| `shared` | `Core`, `Shared`: store + `HostState` + event broadcast behind one lock |
| `commands` | `handle(command)`: project commands |
| `git` | `run`, `toplevel` |
| `error` | `HostError` and its mapping to `ProtocolError` |
| `store` | `Store`, `StoreError`; `store/migrations.rs` holds the schema |

## Connections

1. The first message must be `Hello`. Anything else gets `Rejected` (`InvalidRequest`) and the connection closes; an incompatible major version gets `Rejected` (`VersionMismatch`, from `ProtocolVersion::check`). Otherwise the host answers `Welcome` with `ProtocolVersion::CURRENT`, the identity's ID and name, and the crate version.
2. Each `Request` runs in its own task, so a slow one (git) doesn't hold up the connection. Its `Response` and the events it causes can arrive in either order.
3. `Subscribe { stream: Host }` sends a `HostSnapshot`, then forwards every `HostEvent`. Subscribing again sends a new snapshot and replaces the old subscription. If the connection falls more than 256 events behind, it sends a fresh snapshot instead of the missed events. `Unsubscribe { stream: Host }` stops the events. Thread subscriptions are ignored.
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
- `Unsubscribe` stopping events
- projects surviving a restart
- shutdown closing connections

Unit tests:

- `store`: migrating once and reopening, rejecting a newer schema, a failed migration rolling back to the last good version, project upsert / order / lookup / delete, the `json_valid` check, unreadable rows coming back as `Json` errors, `checkpoint` truncating the WAL.
- `git`: `toplevel` from a subdirectory (native separators), failing outside a repo.

Tests need `git` on `PATH`.

## Dependencies

[`protocol`](protocol.md), [`identity`](identity.md), `rusqlite` (`bundled`), `serde`, `serde_json`, `tokio` (`rt-multi-thread`, `sync`, `macros`, `process`), `tracing`, `thiserror`. Dev: `tempfile`, `tokio` (`time`).
