# client

The one layer between the GPUI views and the host. It does the handshake, sends requests and matches up their replies, and keeps the host and thread states current with `protocol`'s reducer, exposing them as GPUI entities that notify on change. Views never touch channels, the host or processes.

It depends on `protocol` and GPUI, not on `host`: a remote client won't embed a host, so the glue between the two lives in the `kune` binary. It's GPUI-only on purpose; a web or mobile client would be written in another language anyway.

`tokio` is only used for its `sync` channels, which don't need a tokio runtime, so everything runs on GPUI's executor.

## Modules

| Module | Contents |
| --- | --- |
| `transport` | The client's end of a connection |
| `client` | `Client` global, `init`, `ClientInfo`, `ConnectionStatus`: the handshake, reconnecting and request/reply matching |
| `host_store` | `HostStore`, `HostStoreEvent`, `ProjectThreads`: the host stream's state, for the sidebar |
| `thread_store` | A thread's state as a GPUI entity |
| `error` | `TransportError`, `ClientError` |

## Transport

- `Connection { tx: mpsc::Sender<ClientMessage>, rx: mpsc::Receiver<HostMessage> }`: the same shape as `host::Connection`, so the in-process transport (in the `kune` binary, which is the only crate that knows both) just moves the fields across.
- `Transport: 'static` with `connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>>`. Transports that need framing, encoding or Noise encryption (a local socket, WebSocket, the relay) do it all inside `connect` and hand back the same pair of channels, so nothing past the transport changes.
- `TransportError::Io` for when the host can't be reached.

## Client

- `client::init(transport, ClientInfo { device_id, name, version }, cx)`: call once at startup. Sets the `Client` global and starts its connection loop with `cx.spawn`, so everything runs on the main thread.
- `Client::global(cx)`; `client.status()` is an `Entity<ConnectionStatus>` that notifies on every change: `Connecting`, `Connected { host_id, host_name }`, `Reconnecting { attempt }`, `Disconnected { error }`.
- `client.host_store()`: the `Entity<HostStore>` (see [HostStore](#hoststore)).

### Connecting

1. `transport.connect()`, then `Hello` with `ProtocolVersion::CURRENT` and the `ClientInfo`. Requests can be sent from here on; the host handles them after the handshake.
2. `Welcome` sets `Connected` and subscribes to the host stream. `Rejected` sets `Disconnected { error: Rejected(..) }`.
3. When the connection closes or can't be made, pending requests fail with `Disconnected`, the status goes to `Reconnecting { attempt }`, and it retries after a backoff (250 ms doubling up to 10 s; the first attempt after a working connection waits 250 ms). A rejection retries the same way, except `VersionMismatch`, which stays `Disconnected` for good.
4. The read loop handles `Welcome`, `Rejected`, `Response` and `Pong`, and hands `HostSnapshot`/`HostEvent` to the `HostStore`. Thread stream messages are ignored for now.

### Requests

- `request(Command, cx) -> Task<Result<Reply, ClientError>>`: a fresh `RequestId`, a pending `oneshot`, and a 30 s timeout that counts from the call. Replies are matched only by `RequestId`, so they can arrive in any order and before or after the events their command caused. A late reply after a timeout is logged and dropped.
- Typed helpers convert the `Reply`, failing with `UnexpectedReply` when it's the wrong variant: `create_project(root, name) -> Project`, `remove_project(project_id)`, `create_thread(project_id, harness, title, worktree) -> Thread`, `rename_thread(thread_id, title) -> Thread`, `archive_thread(thread_id, archived) -> Thread`, `send_message(thread_id, content)`, `interrupt(thread_id)`, `stop_thread(thread_id)`, `resolve_approval(thread_id, approval_id, decision)`, `list_harnesses() -> Vec<HarnessInfo>`. The ones without a value return `()`. All take `cx: &App` last.

```rust
let task = Client::global(cx).create_thread(project_id, HarnessId::CLAUDE_CODE, None, false, cx);
```

### Errors

`ClientError` (`Clone`, so it can sit in `ConnectionStatus`): `Disconnected` (no connection, or it dropped before the reply), `Rejected(ProtocolError)` (the handshake), `Command(ProtocolError)` (the host refused the command), `UnexpectedReply`, `Timeout`.

## HostStore

`Entity<HostStore>`, owned by the `Client`: the host's `HostState` (projects and threads), what the sidebar shows. Views `cx.observe` it to re-render, or `cx.subscribe` to its events.

- `is_loaded()`: whether the first snapshot has arrived, to tell "no projects" from "not loaded yet".
- `projects() -> &[Project]` in the host's order (creation order); `project(id)`.
- `threads(project_id) -> ProjectThreads { active, archived }`: `Vec<&Thread>`s, most recently updated first (`updated_at`, then `created_at`, then ID, all descending).
- `thread(id)`.

### Keeping current

- On every `Welcome` the client subscribes to `Stream::Host` with `since: None` until a snapshot has arrived, then `Some(state.seq)`, so a reconnect replays what it missed (or gets a snapshot if the host can't replay it, e.g. after a host restart).
- `HostSnapshot` replaces the state; `HostEvent` goes through `HostState::apply`. Each change notifies and emits one `HostStoreEvent`; duplicates do neither.
- A `Gap` resubscribes with `since: Some(state.seq)` (the host replaces the old subscription). Further gaps are ignored until an event applies or a snapshot arrives, since events still in flight from the old subscription would gap too.

### Events

`HostStoreEvent` carries IDs, so look the value up in the store: `Snapshot` (everything may have changed), `ProjectAdded`/`Updated`/`Removed`, `ThreadCreated`/`Updated`/`Removed`. Removing a project also emits `ThreadRemoved` for each of its threads first, since the host only sends `ProjectRemoved`.

```rust
cx.subscribe(&host_store, |this, _, event, cx| {
    if let HostStoreEvent::ThreadCreated(id) = event { /* … */ }
})
.detach();
```

## Tests

`client.rs` tests drive the `Client` with a `FakeTransport` that hands out channel pairs, and play the host by hand: the handshake, a version mismatch not retrying, out-of-order replies, a wrong reply variant, timeouts, a dropped connection failing pending requests and reconnecting, and the host stream feeding the `HostStore` (subscribing on welcome, a gap resubscribing once, a reconnect subscribing from the store's `seq`). `host_store.rs` tests the read methods' sorting, events applying and emitting (including a project removal's threads), and resubscribing once per gap.
