# client

The one layer between the GPUI views and the host. It does the handshake, sends requests and matches up their replies, and keeps the host and thread states current with `protocol`'s reducer, exposing them as GPUI entities that notify on change. Views never touch channels, the host or processes.

It depends on `protocol` and GPUI, not on `host`: a remote client won't embed a host, so the glue between the two lives in the `kune` binary. It's GPUI-only on purpose; a web or mobile client would be written in another language anyway.

`tokio` is only used for its `sync` channels, which don't need a tokio runtime, so everything runs on GPUI's executor.

## Modules

| Module | Contents |
| --- | --- |
| `transport` | The client's end of a connection |
| `client` | `Client`, `init`, `ClientInfo`, `ConnectionStatus`: the handshake, reconnecting, request/reply matching, subscriptions and routing stream messages to the stores |
| `host_store` | `HostStore`, `HostStoreEvent`, `ProjectThreads`: the host stream's state, for the sidebar |
| `thread_store` | `ThreadStore`, `ThreadStoreEvent`: one open thread's stream state |
| `error` | `TransportError`, `ClientError` |

## Transport

- `Connection { tx: mpsc::Sender<ClientMessage>, rx: mpsc::Receiver<HostMessage> }`: the same shape as `host::Connection`, so the in-process transport (`InProcessTransport` in the `kune` binary, which is the only crate that knows both; see [kune](kune.md#local-host)) just moves the fields across.
- `Transport: 'static` with `connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>>`. Transports that need framing, encoding or Noise encryption (a local socket, WebSocket, the relay) do it all inside `connect` and hand back the same pair of channels, so nothing past the transport changes.
- `TransportError::Io` for when the host can't be reached.

## Client

- `client::init(transport, ClientInfo { device_id, name, version }, cx)`: call once at startup. Sets the `Client` global and starts its connection loop with `cx.spawn`, so everything runs on the main thread.
- `Client::global(cx) -> Client`: a cheap handle (an `Rc`), so `Client::global(cx).open_thread(id, cx)` works with `&mut App`.
- `client.status()` is an `Entity<ConnectionStatus>` that notifies on every change: `Connecting`, `Connected { host_id, host_name }`, `Reconnecting { attempt }`, `Disconnected { error }`.
- `client.host_store()`: the `Entity<HostStore>` (see [HostStore](#hoststore)).
- `client.open_thread(thread_id, cx) -> Entity<ThreadStore>` (see [ThreadStore](#threadstore)).

### Connecting

1. `transport.connect()`, then `Hello` with `ProtocolVersion::CURRENT` and the `ClientInfo`. Requests can be sent from here on; the host handles them after the handshake.
2. `Welcome` sets `Connected` and subscribes to the host stream and every open thread, each with `since: Some(store.seq)`, or `None` for a store that hasn't had its first snapshot (`Some(Seq::ZERO)` would get a thread a full replay, which an unloaded store ignores). `Rejected` sets `Disconnected { error: Rejected(..) }`.
3. When the connection closes or can't be made, pending requests fail with `Disconnected`, the status goes to `Reconnecting { attempt }`, and it calls `transport.connect()` again after a backoff (0.5 s doubling up to 10 s; the first attempt after a working connection waits 0.5 s). After the next `Welcome` every subscription is renewed from its store's `seq` (step 2), and the host's replay rules do the rest: a `since` it can't replay from gets a snapshot. No keepalive yet: an in-process connection has no network to time out. A rejection retries the same way, except `VersionMismatch`, which stays `Disconnected` for good.
4. The read loop handles `Welcome`, `Rejected`, `Response` and `Pong`, hands `HostSnapshot`/`HostEvent` to the `HostStore`, and `ThreadSnapshot`/`ThreadEvent`/`ThreadDelta` to that thread's store if it's open (dropped otherwise).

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
- Events before the first snapshot are ignored: a store with nothing subscribes with `since: None`, so a snapshot is on its way and anything earlier is left over from an older subscription.

### Events

`HostStoreEvent` carries IDs, so look the value up in the store: `Snapshot` (everything may have changed), `ProjectAdded`/`Updated`/`Removed`, `ThreadCreated`/`Updated`/`Removed`. Removing a project also emits `ThreadRemoved` for each of its threads first, since the host only sends `ProjectRemoved`.

```rust
cx.subscribe(&host_store, |this, _, event, cx| {
    if let HostStoreEvent::ThreadCreated(id) = event { /* … */ }
})
.detach();
```

## ThreadStore

`Entity<ThreadStore>`: one open thread's `ThreadState`, for the thread view.

- `Client::open_thread(thread_id, cx)` returns the open store for that thread if there is one (the `Client` keeps a `ThreadId → WeakEntity` map), so two views of a thread share it. Otherwise it makes one and, if connected, subscribes with `since: None`.
- The store's `on_release` sends `Unsubscribe` once the last handle is dropped, so subscriptions follow what's on screen. While disconnected nothing is sent: the next `Welcome` only resubscribes stores that are still open.
- Read methods: `thread_id()`, `items()`, `pending_approvals()`, `sessions()`, `active_turn()`, `usage()` (summed over completed turns), `is_loading()` (true until the first snapshot).
- Applies `ThreadSnapshot`, `ThreadEvent` (`ThreadState::apply`) and `ThreadDelta` (`apply_delta`). Gaps and events before the first snapshot work as in the `HostStore`.
- Every change calls `cx.notify()`, including once per delta; GPUI merges notifies into one render per frame, so there's no batching of our own.

### Events

`ThreadStoreEvent` is shaped for `ListState::splice`, so a streaming message re-measures one row instead of the whole list:

- `Reset` after a snapshot.
- `ItemsInserted { range }` when an `ItemStarted`/`ItemCompleted` appends.
- `ItemChanged { index }` when one replaces an existing item, for each delta that changed an item, and for each in-progress item a `SessionEnded` interrupts.

Indices are found from the end of `items()`, like the reducer, so streaming stays cheap. Changes to approvals, turns, sessions and usage only notify.

```rust
cx.subscribe(&store, |this, _, event, cx| match event {
    ThreadStoreEvent::Reset => this.list.reset(count),
    ThreadStoreEvent::ItemsInserted { range } => this.list.splice(range.start..range.start, range.len()),
    ThreadStoreEvent::ItemChanged { index } => this.list.splice(*index..*index + 1, 1),
})
.detach();
```

## Tests

All `#[gpui::test]`, with GPUI's `test-support` feature as a dev-dependency.

Unit tests drive the `Client` with a `FakeTransport` that hands out channel pairs, while the test plays the host on the other end and scripts its `HostMessage`s:

- `client.rs`:
  - the handshake; a version mismatch never retrying; any other rejection retrying
  - out-of-order replies; a reply of the wrong variant; timeouts
  - a dropped connection failing pending requests; backoff doubling to its cap; a failed connect retrying on schedule
  - after a reconnect, the host stream and every open thread resubscribing from their `seq`s
  - the host stream feeding the `HostStore`: subscribing on welcome, a gap resubscribing once
  - `open_thread` sharing one store and sending `Unsubscribe` only when the last handle goes
  - a thread stream feeding its store: a thread opened before connecting subscribes on welcome; snapshot, event and delta; a gap
- `host_store.rs`: the read methods' sorting; events applying and emitting, including a removed project's threads; resubscribing once per gap.
- `thread_store.rs`:
  - loading
  - the splice events for inserts, updates and deltas (none for a finished item)
  - deltas to two streaming items getting their own indices
  - a session ending
  - resubscribing once per gap

`tests/host.rs` is an integration test against a real `Host` with a `FakeHarness`, over an in-process transport like the app's, in a temporary git repo. It connects, creates a project and a thread, opens the thread, sends a message, and checks that the `ThreadStore` ends up with the user message and the streamed reply, both completed. The host answers from its own threads, so it calls `cx.executor().allow_parking()` and waits with `cx.condition`. `host`, `identity`, `serde_json` and `tempfile` are dev-dependencies only; the crate itself still doesn't depend on `host`.
