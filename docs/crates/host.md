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

## Modules

| Module | Contents |
| --- | --- |
| `config` | `HostConfig` |
| `host` | `Host`: `start`, `connect`, `shutdown` |
| `connection` | `Connection`, the handshake, and the task serving each client |
| `error` | `HostError` and its mapping to `ProtocolError` |

## Connections

1. The first message must be `Hello`. Anything else gets `Rejected` (`InvalidRequest`) and the connection closes; an incompatible major version gets `Rejected` (`VersionMismatch`, from `ProtocolVersion::check`). Otherwise the host answers `Welcome` with `ProtocolVersion::CURRENT`, the identity's ID and name, and the crate version.
2. `Request` answers `Unsupported`.
3. `Subscribe { stream: Host }` sends an empty `HostSnapshot`. Thread subscriptions and `Unsubscribe` are ignored.
4. `Ping` gets `Pong`. A second `Hello` and `Unknown` are ignored.

The task ends when the client drops its `tx` or the host stops.

## Tests

`tests/host.rs` drives a real `Host` through `Connection`s: the handshake and both rejections, pings, a refused request, the empty host snapshot, and shutdown closing connections.

## Dependencies

[`protocol`](protocol.md), [`identity`](identity.md), `tokio` (`rt-multi-thread`, `sync`), `tracing`, `thiserror`. Dev: `tempfile`, `tokio` (`macros`).
