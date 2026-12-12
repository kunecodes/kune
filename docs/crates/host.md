# host

The host: owns projects, threads and their harness processes, persists them in SQLite, and serves [`protocol`](protocol.md) clients. No GPUI. It runs on its own thread with its own multi-threaded tokio runtime, so it can later move into a separate daemon unchanged.

Clients only ever talk to it in protocol messages, over a `Connection`. There is no separate Rust API for the UI: the in-process app and a remote client speak the same protocol.

Still mostly a skeleton: the handshake, requests, pings and host-stream subscriptions work, but only `ListHarnesses` is implemented and no events are emitted yet.

## API

```rust
let host = Host::start(HostConfig { claude_path, ..HostConfig::new(identity) })?;
let conn: Connection = host.connect();
host.shutdown().await;
```

- `HostConfig { identity, db_file, worktrees_dir, claude_path }`: everything the host needs from outside. `HostConfig::new(identity)` uses `paths::host_db_file()` and `paths::worktrees_dir()` and looks `claude` up on `PATH`. The app fills it from its settings; the host never reads the `settings` crate. `identity` gives the `host_id` and `host_name` in `Welcome`, and later the Noise keys.
- `Host::start(config) -> Result<Host, HostError>`: opens the store and builds the runtime on the caller's thread (so those errors come back directly), then runs the host actor on a thread named `kune-host`. The database's parent directory must exist.
- `Host::connect() -> Connection`: a new in-process connection, served by its own task in the host runtime. Works after `shutdown` too, but the connection closes immediately.
- `Host::shutdown(self)` (async, any executor): stops the actor and its thread actors, shuts the runtime down (5 s timeout), and resolves once the host thread is done. Every open connection's `rx` then returns `None`. Dropping a `Host` also stops it, without waiting.
- `Connection { tx: mpsc::Sender<ClientMessage>, rx: mpsc::Receiver<HostMessage> }`: bounded tokio channels (256). `tokio::sync` doesn't need a tokio runtime, so GPUI's executor can use them directly. This is the in-process transport; other transports bridge onto it.
- `HostError`: `Store(StoreError)`, `Runtime(io::Error)`, `Spawn(io::Error)`.

## Modules

| Module | Contents |
| --- | --- |
| `host` | `Host` and the host actor: one task owning the store, the harnesses, the `HostState` and a `ThreadHandle` per running thread |
| `connection` | `Connection` and the task serving each one |
| `thread` | `ThreadHandle::spawn(thread_id)` (inside the host runtime) and `stop()`: one actor per thread. No messages yet |
| `store` | `Store` over `rusqlite` |
| `git` | `git::run(cwd, args)` |
| `harness` | The `Harness` trait, `harness::all(&config)` |
| `harness::claude_code` | `ClaudeCode` |

## Host actor

- Its inbox is an unbounded `mpsc`, shared by `Host` and every connection task. Messages: `Request { command, reply }` (`oneshot`), `SubscribeHost { reply }`, `Shutdown`.
- `ListHarnesses` returns each harness's `info()`. `Command::Unknown` and every not-yet-implemented command answer `ErrorCode::Unsupported`.
- Holds the `HostState` and a `broadcast` of `(Seq, HostEvent)` (buffer 1024). `SubscribeHost` clones the state and subscribes to the broadcast in the same step, so no event falls between the snapshot and the live stream.
- On `Shutdown` it stops every thread actor and waits for them, then the runtime shuts down, which drops the connection tasks.

## Connections

Each connection task follows the protocol's handshake and subscription rules:

1. The first message must be `Hello`. Anything else gets `Rejected` (`InvalidRequest`) and the connection closes; an incompatible major version gets `Rejected` (`VersionMismatch`, from `ProtocolVersion::check`). Otherwise the host answers `Welcome` with `ProtocolVersion::CURRENT`, the identity's ID and name, and the crate version.
2. `Request`: each runs in its own task, so a slow command doesn't hold up pings or events. Responses can arrive out of order; they carry the request's ID.
3. `Subscribe { stream: Host }`: always a `HostSnapshot` (events aren't kept for replay yet, so `since` is ignored), then live `HostEvent`s. If the connection falls more than the broadcast buffer behind, it gets a fresh snapshot instead. `Unsubscribe { stream: Host }` stops the events.
4. Thread streams are ignored for now. `Ping` gets `Pong`. A second `Hello` and `Unknown` are ignored.

The task ends when the client drops its `tx`, the client's `rx` is dropped, or the host stops.

## Store

- `Store::open(path)` / `open_in_memory()`: sets `busy_timeout` 5 s, `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, then migrates.
- Migrations are the `MIGRATIONS` SQL list in `store.rs`; `PRAGMA user_version` is how many have been applied. Each runs in its own transaction. Only append. Empty for now.
- `schema_version()`. `StoreError`: `Sqlite(rusqlite::Error)`, `TooNew { found, supported }` when the database comes from a newer build.

## Git

`git::run(cwd, args) -> Result<String, GitError>` runs `git` from `PATH` in `cwd` and returns trimmed stdout. The process is killed if the future is dropped. `GitError`: `Spawn(io::Error)`, `Failed { args, stderr }` for a non-zero exit.

## Harnesses

- `Harness: Send + Sync`: `id() -> HarnessId`, `name()`, `binary() -> Option<&Path>` (the resolved executable, `None` if not installed) and a provided `info() -> HarnessInfo` (`available` is `binary().is_some()`, `version` is `None` for now).
- `ClaudeCode::new(path)`: resolves `path`, or `claude` on `PATH`, with `which` at construction.

## Tests

`tests/host.rs` drives a real `Host` through `Connection`s: the handshake and both rejections, requests, ping, the host snapshot, and connections closing on shutdown.

## Dependencies

[`protocol`](protocol.md), [`identity`](identity.md), [`paths`](paths.md), `tokio` (`rt-multi-thread`, `process`, `sync`, `io-util`, `time`, `macros`), `rusqlite` (`bundled`), `which`, `tracing`, `thiserror`, `serde_json`. Dev: `tempfile`.
