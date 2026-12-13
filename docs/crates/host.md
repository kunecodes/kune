# host

The host: will own projects, threads and their harness processes, and serves [`protocol`](protocol.md) clients. No GPUI. It runs on its own thread with its own multi-threaded tokio runtime, so it can later move into a separate daemon unchanged.

Clients only ever talk to it in protocol messages, over a `Connection`. There is no separate Rust API for the UI: the in-process app and a remote client speak the same protocol.

Stripped back to a skeleton on 2026-12-13 to be rebuilt one feature at a time. Working so far: startup, shutdown, in-process connections, the handshake and pings. Every request answers `Unsupported`, the host stream is an empty snapshot, and thread subscriptions get nothing.

## API

```rust
let host = Host::start(HostConfig::new(identity))?;
let conn: Connection = host.connect();
host.shutdown().await;
```

- `HostConfig { identity }`: everything the host needs from outside. The app fills it; the host never reads the `settings` crate. `identity` gives the `host_id` and `host_name` in `Welcome`.
- `Host::start(config) -> Result<Host, HostError>`: builds the runtime and runs it on a thread named `kune-host` until shutdown.
- `Host::connect() -> Connection`: a new in-process connection, served by its own task in the host runtime. After `shutdown` the connection closes immediately.
- `Host::shutdown(&self)` (async, any executor; only the first call waits): shuts the runtime down (5 s timeout), which drops every connection task, and resolves once the host thread is done. Every open connection's `rx` then returns `None`. Dropping a `Host` also stops it, without waiting.
- `Connection { tx: mpsc::Sender<ClientMessage>, rx: mpsc::Receiver<HostMessage> }`: bounded tokio channels (256). `tokio::sync` doesn't need a tokio runtime, so GPUI's executor can use them directly. This is the in-process transport; other transports bridge onto it.
- `HostError`: `Unsupported(msg)` → `ErrorCode::Unsupported`; `Runtime`, `Spawn` (from `start`) → `Internal`. `From<HostError> for ProtocolError` is the only place host errors cross into the protocol.

## Store

`Store` is the host's SQLite database (`rusqlite`, bundled), normally at `paths::host_db_file()`. It blocks, and it isn't wired into `Host` yet.

- Rows are the protocol types stored as JSON blobs: `id TEXT PRIMARY KEY` and `json TEXT NOT NULL CHECK (json_valid(json))`, in `STRICT` tables. A real column exists only for something SQL has to work with (keys, foreign keys, ordering), never just to mirror a field. So adding a field to a protocol type needs no migration, as long as it's `#[serde(default)]` or `Option`.
- `Store::open(path)` / `open_in_memory()` turn on WAL, `synchronous = NORMAL`, `foreign_keys` and a 5 s busy timeout, then migrate.
- Migrations are the SQL strings in `store/migrations.rs`. `PRAGMA user_version` counts how many have run. Each one runs in its own transaction together with its version bump, so a failed migration leaves the schema at the last good version. A database newer than the build fails with `StoreError::TooNew`. Only ever append; never edit a migration that has shipped.
- Projects: `projects()` returns them in insertion order, `project(id) -> Option`, `put_project` upserts by ID (a replaced project keeps its place in the order), and `delete_project(id) -> bool` returns whether the project existed.
- `close(self)` checkpoints the WAL (`TRUNCATE`) and closes the database.
- `StoreError`: `Sqlite`, `Json` (a stored row doesn't deserialize), `TooNew { found, supported }`.

Schema v1: `projects`.

## Modules

| Module | Contents |
| --- | --- |
| `config` | `HostConfig` |
| `host` | `Host`: `start`, `connect`, `shutdown` |
| `connection` | `Connection`, the handshake, and the task serving each client |
| `error` | `HostError` and its mapping to `ProtocolError` |
| `store` | `Store`, `StoreError`; `store/migrations.rs` holds the schema |

## Connections

1. The first message must be `Hello`. Anything else gets `Rejected` (`InvalidRequest`) and the connection closes; an incompatible major version gets `Rejected` (`VersionMismatch`, from `ProtocolVersion::check`). Otherwise the host answers `Welcome` with `ProtocolVersion::CURRENT`, the identity's ID and name, and the crate version.
2. `Request` answers `Unsupported`.
3. `Subscribe { stream: Host }` sends an empty `HostSnapshot`. Thread subscriptions and `Unsubscribe` are ignored.
4. `Ping` gets `Pong`. A second `Hello` and `Unknown` are ignored.

The task ends when the client drops its `tx` or the host stops.

## Tests

`tests/host.rs` drives a real `Host` through `Connection`s: the handshake and both rejections, pings, a refused request, the empty host snapshot, and shutdown closing connections.

The `store` unit tests cover: migrating once and reopening, rejecting a newer schema, a failed migration rolling back to the last good version, project upsert / order / lookup / delete, the `json_valid` check, unreadable rows coming back as `Json` errors, and `close` checkpointing the WAL.

## Dependencies

[`protocol`](protocol.md), [`identity`](identity.md), `rusqlite` (`bundled`), `serde`, `serde_json`, `tokio` (`rt-multi-thread`, `sync`), `tracing`, `thiserror`. Dev: `tempfile`, `tokio` (`macros`).
