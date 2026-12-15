# client

The one layer between the GPUI views and the host. It does the handshake, sends requests and matches up their replies, and keeps the host and thread states current with `protocol`'s reducer, exposing them as GPUI entities that notify on change. Views never touch channels, the host or processes.

It depends on `protocol`, [`relay`](relay.md), [`local_link`](local_link.md) and GPUI, not on `host`: a remote client won't embed a host, so the glue between the two lives in the `kune` binary. It's GPUI-only on purpose; a web or mobile client would be written in another language anyway.

Everything runs on GPUI's executor; `tokio`'s `sync` channels don't need a tokio runtime. The exceptions are `RelayTransport` and `LocalTransport`, whose sockets run on tokio runtimes of their own.

## Modules

| Module | Contents |
| --- | --- |
| `transport` | The client's end of a connection |
| `relay_transport` | `RelayTransport`: a paired host through the relay |
| `local_transport` | `LocalTransport`: a host in another process on this device |
| `hosts` | `Hosts`, `HostsEvent`, `HostSpec`, `HostId`, `init`: every host the app talks to, each with its own `Client` |
| `client` | `Client`, `ClientInfo`, `ConnectionStatus`: one host's connection: the handshake, reconnecting, request/reply matching, subscriptions and routing stream messages to the stores |
| `host_store` | `HostStore`, `HostStoreEvent`, `ProjectThreads`: the host stream's state, for the sidebar |
| `thread_store` | `ThreadStore`, `ThreadStoreEvent`: one open thread's stream state |
| `error` | `TransportError`, `ClientError` |

## Transport

- `Connection { tx: mpsc::Sender<ClientMessage>, rx: mpsc::Receiver<HostMessage> }`: the same shape as `host::Connection`, so the in-process transport (`InProcessTransport` in the `kune` binary, which is the only crate that knows both; see [kune](kune.md#local-host)) just moves the fields across.
- `Transport: 'static` with `connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>>`. Transports that need framing, encoding or Noise encryption (a local socket, WebSocket, the relay) do it all inside `connect` and hand back the same pair of channels, so nothing past the transport changes.
- `TransportError::Io` for when the host can't be reached; `TransportError::Relay(relay::LinkError)` for when it can't be through the relay.
- `keepalive(&self) -> Option<Keepalive>`: `None` by default (an in-process connection can't go quiet without closing); `RelayTransport` returns `Keepalive::DEFAULT`.

### Keepalive

`Keepalive { interval, timeout }`, `DEFAULT` 15 s / 10 s. While a session is open, `interval` with nothing from the host sends `Ping`; then if nothing at all arrives within `timeout` (`Pong` or any other message), the client logs "the host stopped answering" and ends the connection, which fails pending requests and reconnects as in step 3. Every message from the host restarts the wait. A `Ping` that doesn't fit the outbox counts as sent, since a host that isn't reading is what the timeout catches. The client's pings are also what keeps the host from dropping a quiet device ([host](host.md#relay)); the relay socket under them has its own keepalive ([relay](relay.md#socket)).

### RelayTransport

- `RelayTransport::new(LocalDevice, HostTarget) -> io::Result<Self>` (both re-exported from [`relay`](relay.md)): this device's ID and private key, and the paired host's relay URL, ID and public key.
- GPUI's executor has no tokio reactor, so it owns a one-worker tokio runtime (`kune-relay` thread). Each `connect` runs `relay::connect_to_host` there (WebSocket, Noise IK handshake to the host's key, 15 s timeout) and awaits the task from GPUI's side; the link's task stays on that runtime, framing and encrypting, until the connection ends.
- A host that refuses, is offline or can't be reached fails `connect` like any other transport, so the client's reconnect loop retries it with backoff.

### LocalTransport

- `LocalTransport::new(path) -> io::Result<Self>`: a host in another process on this device ([`kune-host`](kune_host.md)), over the local socket at `path` ([`local_link`](local_link.md)). Like `RelayTransport` it owns a one-worker tokio runtime (`kune-local-host`), where each `connect` runs `local_link::connect_channels`.
- No keepalive: the socket closes when the other process stops, which ends the connection and starts the reconnect loop. Nothing listening fails `connect` with `TransportError::Io`.

## Hosts

The app talks to any number of hosts: its own, in process, and the hosts of paired devices, through the relay. Each has its own `Client`, with its own transport, connection loop, `HostStore` and thread stores; nothing is shared between them.

- `client::init(cx) -> Entity<Hosts>`: call once at startup. Sets the `Hosts` global, empty.
- `Hosts::global(cx) -> Entity<Hosts>`; `Hosts::client(host_id, cx) -> Option<Client>` for the common lookup.
- `hosts.add(HostSpec { id, name, local }, transport, ClientInfo { device_id, name, version }, cx) -> Client`: starts the host's connection loop with `cx.spawn` (everything runs on the main thread); `Hosts` owns the task. A host already added under the same ID is replaced. `name` is shown until the host's `Welcome` names it; `local` marks the host on this device.
- `hosts.remove(host_id, cx) -> bool`: stops the connection loop and closes the connection. Views still holding its `Client` see it `Disconnected`.
- Reading: `clients()` (in the order they were added), `get(host_id)`, `local()`, `len()`, `is_empty()`.
- `HostsEvent::Added(host_id)` / `Removed(host_id)`; every change also notifies. Views that show every host (the sidebar, the workspace) watch each host's `HostStore` as it's added and drop it when it's removed.
- `HostId` is the host device's `DeviceId`.

## Client

- `Client` is a cheap handle (an `Rc`), so `client.open_thread(id, cx)` works with `&mut App`. Views keep the `Client` of the host they show.
- `host_id()`, `is_local()`, `name()` (the host's own name once `Welcome` gives it, else the `HostSpec` name).
- `client.status()` is an `Entity<ConnectionStatus>` that notifies on every change: `Connecting`, `Connected { host_id, host_name }`, `Reconnecting { attempt }`, `Disconnected { error }`.
- `client.host_store()`: the `Entity<HostStore>` (see [HostStore](#hoststore)).
- `client.open_thread(thread_id, cx) -> Entity<ThreadStore>` (see [ThreadStore](#threadstore)).

### Connecting

1. `transport.connect()`, then `Hello` with `ProtocolVersion::CURRENT` and the `ClientInfo`. Requests can be sent from here on; the host handles them after the handshake.
2. `Welcome` sets `Connected` and subscribes to the host stream (`since: None`) and to every open thread with `since: Some(store.seq)`, or `None` for a thread store that hasn't had its first snapshot (`Some(Seq::ZERO)` would get a full replay, which an unloaded store ignores). `Rejected` sets `Disconnected { error: Rejected(..) }`.
3. When the connection closes or can't be made, pending requests fail with `Disconnected`, the status goes to `Reconnecting { attempt }`, and it calls `transport.connect()` again after a backoff (0.5 s doubling up to 10 s; the first attempt after a working connection waits 0.5 s). After the next `Welcome` every subscription is renewed (step 2): the host stream starts over with a fresh snapshot, and threads go by the host's replay rules (a `since` it can't replay from gets a snapshot). A transport whose connection can die silently asks for a keepalive (`Transport::keepalive`, see [Keepalive](#keepalive)); a dead connection then ends like a closed one. A rejection retries the same way, except `VersionMismatch` and `Unauthorized` (an unpaired device), which stay `Disconnected` for good: retrying can't help until the app is updated or the device is paired again.
4. The read loop handles `Welcome`, `Rejected`, `Response` and `Pong`, hands `HostSnapshot`/`HostEvent` to the `HostStore`, and `ThreadSnapshot`/`ThreadEvent`/`ThreadDelta` to that thread's store if it's open (dropped otherwise).

### Requests

- `request(Command, cx) -> Task<Result<Reply, ClientError>>`: a fresh `RequestId`, a pending `oneshot`, and a 30 s timeout that counts from the call. Replies are matched only by `RequestId`, so they can arrive in any order and before or after the events their command caused. A late reply after a timeout is logged and dropped.
- Typed helpers convert the `Reply`, failing with `UnexpectedReply` when it's the wrong variant: `create_project(root, name) -> Project`, `remove_project(project_id)`, `create_thread(project_id, harness, title, worktree, config) -> Thread`, `set_thread_config(thread_id, config) -> Thread`, `rename_thread(thread_id, title) -> Thread`, `archive_thread(thread_id, archived) -> Thread`, `send_message(thread_id, content)`, `interrupt(thread_id)`, `stop_thread(thread_id)`, `resolve_approval(thread_id, approval_id, decision)`, `list_harnesses() -> Vec<HarnessInfo>`, `generate_text(harness, model, prompt) -> String`, `list_folders(path) -> FolderListing`, `list_paired_devices() -> Vec<PairedDevice>` (only this device's host answers), `project_icon(project_id) -> Option<Arc<gpui::Image>>` (decoded from base64; `None` when there's no icon, its media type isn't one GPUI draws, it won't decode, or the host predates 0.6 and answers `Unsupported`). `upload_attachment(name, bytes) -> Attachment` (base64-encoded on the background executor, then `UploadAttachment`) and `attachment_image(path) -> Option<Arc<gpui::Image>>` (`GetAttachment`, decoded on the background executor; `None` when its media type isn't one GPUI draws). The ones without a value return `()`. All take `cx: &App` last.

```rust
let task = client.create_thread(project_id, HarnessId::CLAUDE_CODE, None, false, RunConfig::default(), cx);
```

### Errors

`ClientError` (`Clone`, so it can sit in `ConnectionStatus`): `Disconnected` (no connection, or it dropped before the reply), `Rejected(ProtocolError)` (the handshake), `Command(ProtocolError)` (the host refused the command), `UnexpectedReply`, `Timeout`.

## HostStore

`Entity<HostStore>`, owned by the `Client`: the host's `HostState` (projects and threads), what the sidebar shows. Views `cx.observe` it to re-render, or `cx.subscribe` to its events.

- `is_loaded()`: whether the first snapshot has arrived, to tell "no projects" from "not loaded yet".
- `projects() -> &[Project]` in the host's order (creation order); `project(id)`.
- `threads(project_id) -> ProjectThreads { active, archived }`: `Vec<&Thread>`s, most recently updated first (`updated_at`, then `created_at`, then ID, all descending).
- `thread(id)`.
- `harness(&id) -> Option<&HarnessInfo>`: a harness and its models, as of the last snapshot.

### Keeping current

- On every `Welcome` the client subscribes to `Stream::Host`; the host answers with a snapshot, then live events. Until that snapshot arrives the store keeps showing what it had.
- `HostSnapshot` replaces the state, whenever it comes; `HostEvent` goes through `HostState::apply`. Each change notifies and emits one `HostStoreEvent`; an `Unknown` event does neither.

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
- Applies `ThreadSnapshot`, `ThreadEvent` (`ThreadState::apply`) and `ThreadDelta` (`apply_delta`). A `Gap` resubscribes with `since: Some(state.seq)` (the host replaces the old subscription); further gaps are ignored until an event applies or a snapshot arrives, since events still in flight from the old subscription would gap too. Events before the first snapshot are ignored: a snapshot is on its way, and anything earlier is left over from an older subscription.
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

All `#[gpui::test]`, except `relay_transport.rs`'s. Dev-dependencies: `gpui` (`test-support`), [`host`](host.md), [`identity`](identity.md), `serde_json`, `tempfile`, `uuid`.

Unit tests drive the `Client` with a `FakeTransport` that hands out channel pairs, while the test plays the host on the other end and scripts its `HostMessage`s:

- `client.rs`:
  - the handshake; a version mismatch or `Unauthorized` never retrying; any other rejection retrying
  - out-of-order replies; a reply of the wrong variant; timeouts
  - a dropped connection failing pending requests; backoff doubling to its cap; a failed connect retrying on schedule
  - after a reconnect, the host stream resubscribing and every open thread resubscribing from its `seq`
  - the host stream feeding the `HostStore`: subscribing on welcome, keeping the old state across a reconnect until the new snapshot replaces it
  - `open_thread` sharing one store and sending `Unsubscribe` only when the last handle goes
  - a thread stream feeding its store: a thread opened before connecting subscribes on welcome; snapshot, event and delta; a gap
  - two hosts connecting on their own, and removing one leaving it `Disconnected` while the other stays connected
  - keepalive: a quiet host pinged on schedule and kept while it answers; any message putting off the ping; a host silent past the timeout dropped and reconnected; no pings from a transport without keepalive
- `host_store.rs`: the read methods' sorting; events applying and emitting, including a removed project's threads; a later snapshot replacing everything.
- `thread_store.rs`:
  - loading
  - the splice events for inserts, updates and deltas (none for a finished item)
  - deltas to two streaming items getting their own indices
  - a session ending
  - resubscribing once per gap

Integration tests (`tests/host.rs`) run the `Client` against a real `Host` with a `FakeHarness`, over an in-process transport like the app's:

- a message reaching the `ThreadStore` (the user message and the streamed reply, completed, one session), the thread going back to `Idle`, and a second `open_thread` sharing the store
- with a holding `FakeHarness`: the thread `Running` mid-turn, `interrupt` ending the turn with the message `Interrupted`, and `stop_thread` ending the session as `Stopped`
- a host listening on a local socket, reached with `LocalTransport`: connecting, `list_paired_devices`, and `Reconnecting` once the host stops

`relay_transport.rs` (a plain `#[test]`): `connect` awaited outside any tokio runtime (`futures::executor::block_on`), reaching an unreachable relay and failing with `TransportError::Relay`. The link itself is tested in [`relay`](relay.md#tests).
