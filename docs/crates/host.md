# host

The host: owns projects, threads and their harness processes, persists them in SQLite, and answers client [`protocol`](protocol.md) commands. No GPUI. It runs on its own thread with its own multi-threaded tokio runtime, so it can later move into a separate daemon unchanged.

Currently a skeleton: the actors, store, git helper and harness trait exist, but only `ListHarnesses` is implemented.

## API

- `HostConfig { db_file, worktrees_dir, claude_path }`: everything the host needs from outside. `Default` uses `paths::host_db_file()` and `paths::worktrees_dir()` and looks `claude` up on `PATH`. The app fills it from its settings; the host never reads the `settings` crate.
- `host::start(config) -> Result<HostHandle, HostError>`: opens the store and builds the runtime on the caller's thread (so those errors come back directly), then runs the host actor on a thread named `kune-host`. The database's parent directory must exist.
- `HostHandle`:
  - `request(command) -> impl Future<Output = Result<Reply, ProtocolError>>`: sends a command to the host actor. The future isn't tied to tokio, so GPUI's executor can await it. Fails with `ErrorCode::Internal` ("host stopped") if the host is gone.
  - `shutdown(self)`: closes the actor's inbox and joins the host thread. Dropping the handle also stops the host, without waiting.
- `HostError`: `Store(StoreError)`, `Runtime(io::Error)`, `Spawn(io::Error)`.

## Modules

| Module | Contents |
| --- | --- |
| `host` | `start`, `HostHandle` and the host actor: one task owning the store, the harnesses and a `ThreadHandle` per running thread |
| `thread` | `ThreadHandle::spawn(thread_id)` (inside the host runtime) and `stop()`: one actor per thread. No messages yet |
| `connection` | `Connection`: one client's outbox (`mpsc::UnboundedSender<HostMessage>`) and its subscribed `Stream`s |
| `store` | `Store` over `rusqlite` |
| `git` | `git::run(cwd, args)` |
| `harness` | The `Harness` trait, `harness::all(&config)` |
| `harness::claude_code` | `ClaudeCode` |

## Host actor

- Messages arrive on an unbounded `mpsc` channel, so callers outside tokio can send without blocking. Each request carries a `oneshot` for the reply.
- `ListHarnesses` returns each harness's `info()`. `Command::Unknown` and every not-yet-implemented command answer `ErrorCode::Unsupported`.
- When the inbox closes, it stops every thread actor and waits for them before the runtime shuts down.

## Store

- `Store::open(path)` / `open_in_memory()`: sets `busy_timeout` 5 s, `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, then migrates.
- Migrations are the `MIGRATIONS` SQL list in `store.rs`; `PRAGMA user_version` is how many have been applied. Each runs in its own transaction. Only append. Empty for now.
- `schema_version()`. `StoreError`: `Sqlite(rusqlite::Error)`, `TooNew { found, supported }` when the database comes from a newer build.

## Git

`git::run(cwd, args) -> Result<String, GitError>` runs `git` from `PATH` in `cwd` and returns trimmed stdout. The process is killed if the future is dropped. `GitError`: `Spawn(io::Error)`, `Failed { args, stderr }` for a non-zero exit.

## Harnesses

- `Harness: Send + Sync`: `id() -> HarnessId`, `name()`, `binary() -> Option<&Path>` (the resolved executable, `None` if not installed) and a provided `info() -> HarnessInfo` (`available` is `binary().is_some()`, `version` is `None` for now).
- `ClaudeCode::new(path)`: resolves `path`, or `claude` on `PATH`, with `which` at construction.

## Dependencies

[`protocol`](protocol.md), [`paths`](paths.md), `tokio` (`rt-multi-thread`, `process`, `sync`, `io-util`, `time`, `macros`), `rusqlite` (`bundled`), `which`, `tracing`, `thiserror`, `serde_json`. Dev: `tempfile`.
