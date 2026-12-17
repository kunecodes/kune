# client

The one layer between the GPUI views and the host. It does the handshake, sends requests and matches up their replies, and keeps the host and thread states current with `protocol`'s reducer, exposing them as GPUI entities that notify on change. Views never touch channels, the host or processes.

It depends on `protocol` and GPUI, not on `host`: a remote client won't embed a host, so the glue between the two lives in the `kune` binary. It's GPUI-only on purpose; a web or mobile client would be written in another language anyway.

`tokio` is only used for its `sync` channels, which don't need a tokio runtime, so everything runs on GPUI's executor.

## Modules

| Module | Contents |
| --- | --- |
| `transport` | The client's end of a connection |
| `client` | `Client`, `ClientInfo`, `ConnectionStatus`: one host's connection: the handshake, reconnecting, request/reply matching, subscriptions and routing stream messages to the stores |
| `hosts` | `Hosts`, `init`: every host the app talks to, a `Client` each |
| `host_store` | `HostStore`, `HostStoreEvent`, `ProjectThreads`: the host stream's state, for the sidebar |
| `thread_store` | `ThreadStore`, `ThreadStoreEvent`: one open thread's stream state |
| `error` | `TransportError`, `ClientError` |

## Transport

- `Connection { tx: mpsc::Sender<ClientMessage>, rx: mpsc::Receiver<HostMessage> }`: the same shape as `host::Connection`, so the in-process transport (`InProcessTransport` in the `kune` binary, which is the only crate that knows both; see [kune](kune.md#local-host)) just moves the fields across.
- `Transport: 'static` with `connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>>`. Transports that need framing, encoding or Noise encryption (a local socket, WebSocket, the relay) do it all inside `connect` and hand back the same pair of channels, so nothing past the transport changes.
- `TransportError::Io` for when the host can't be reached.

## Hosts

The app talks to several hosts: this device's own, and the hosts of other devices it paired with over the relay (see [remote](remote.md#other-devices-hosts)). Each has its own `Client`, with its own connection, `HostStore` and open threads. IDs are UUIDv7s, unique across hosts, so a project or thread ID alone finds its host.

- `client::init(transport, ClientInfo { device_id, name, version }, cx)`: call once at startup with the transport to this device's own host, whose ID is `device_id`. Sets the `Hosts` global (an `Entity<Hosts>`) with the local `Client`, whose connection loop runs with `cx.spawn`, so everything runs on the main thread.
- `Hosts::global(cx)`; it notifies when a host is added or removed.
- `local()` (always first), `is_local(&client)`, `clients()` (local first, then remote hosts in the order they were added), `get(host_id)`, `name(host_id)` (a remote host's device name; `None` for the local one), `device_name(host_id)` (the local one's too, from `ClientInfo`), `is_connected(host_id, cx)`, `remote_ids()`.
- `thread(id, cx)` / `project(id, cx)`: looked up in every host's store; `host_of_thread` / `host_of_project` give the `Client` that has it.

### Project groups

A project lives on one host, a folder on that device. The same repository on several devices shows as one project: `Hosts::project_groups(cx) -> Vec<ProjectGroup>` (`group_projects` over every host's projects, in `clients()` order) puts copies with the same `Project::repo` together, at most one per device, so a second clone on the same device and every folder outside git stay on their own. `ProjectGroup { id, name, copies: Vec<ProjectCopy { host_id, project_id }> }`: `id` and `name` are the first copy's, this device's when it has one. `copy_on(host_id)`, `contains(project_id)`. `group_of(project_id, cx)` finds a copy's group; `group_threads(&group, cx)` is every copy's active threads, sorted like `HostStore::threads`.
- `add(host_id, name, transport, cx)`: starts a `Client` for another device's host with the same `ClientInfo`; renames it if it's already there. `remove(host_id, cx)` stops it for good: its connection loop is dropped, pending requests fail with `Disconnected` and its status becomes `Disconnected`. Views still holding it keep its last state.

## Client

- `Client::local(cx) -> Client`: this device's own host. A cheap handle (an `Rc`), so `Client::local(cx).open_thread(id, cx)` works with `&mut App`.
- `Client::for_thread(thread_id, cx)` / `Client::for_project(project_id, cx)`: the client of the host whose store has it, or the local one when no store does (yet).
- `client.host_id()`; `client.same(&other)` (the same host's client).
- `client.status()` is an `Entity<ConnectionStatus>` that notifies on every change: `Connecting`, `Connected { host_id, host_name }`, `Reconnecting { attempt }`, `Disconnected { error }`.
- `client.host_store()`: the `Entity<HostStore>` (see [HostStore](#hoststore)).
- `client.open_thread(thread_id, cx) -> Entity<ThreadStore>` (see [ThreadStore](#threadstore)).
- `client.load_thread(thread_id, cx) -> Task<Result<Entity<ThreadStore>, ClientError>>`: `open_thread`, resolved once the snapshot is in (right away if the store is already loaded). `Disconnected` at once while not connected, `Timeout` after 30s without a snapshot. For one-off reads of a thread that isn't open (the sidebar's menu); drop the store when done so the stream unsubscribes.

### Connecting

1. `transport.connect()`, then `Hello` with `ProtocolVersion::CURRENT` and the `ClientInfo`. Requests can be sent from here on; the host handles them after the handshake.
2. `Welcome` sets `Connected` and subscribes to the host stream (`since: None`) and to every open thread with `since: Some(store.seq)`, or `None` for a thread store that hasn't had its first snapshot (`Some(Seq::ZERO)` would get a full replay, which an unloaded store ignores). `Rejected` sets `Disconnected { error: Rejected(..) }`.
3. When the connection closes or can't be made, pending requests stay pending, the status goes to `Reconnecting { attempt }`, and it calls `transport.connect()` again after a backoff (0.5 s doubling up to 10 s; the first attempt after a working connection waits 0.5 s). After the next `Welcome` every subscription is renewed (step 2) and every pending request is sent again under its `RequestId` (a host runs a request it has already seen only once; see [host](host.md#requests)): the host stream starts over with a fresh snapshot, and threads go by the host's replay rules (a `since` it can't replay from gets a snapshot). No keepalive yet: an in-process connection has no network to time out. A rejection retries the same way, except `VersionMismatch`, which stays `Disconnected` for good.
4. The read loop handles `Welcome`, `Rejected`, `Response` and `Pong`, hands `HostSnapshot`/`HostEvent` to the `HostStore`, and `ThreadSnapshot`/`ThreadEvent`/`ThreadDelta` to that thread's store if it's open (dropped otherwise).

### Requests

- `request(Command, cx) -> Task<Result<Reply, ClientError>>`: a fresh `RequestId`, a pending `oneshot`, and a 30 s timeout that counts from the call. Replies are matched only by `RequestId`, so they can arrive in any order and before or after the events their command caused. A late reply after a timeout is logged and dropped. A request outlives a dropped connection: it's sent again after the reconnect and fails only on its timeout, `stop()`, or a `VersionMismatch`.
- Typed helpers convert the `Reply`, failing with `UnexpectedReply` when it's the wrong variant: `create_project(root, name) -> Project`, `remove_project(project_id)`, `create_thread(project_id, harness, title, worktree, config) -> Thread`, `set_thread_config(thread_id, config) -> Thread`, `rename_thread(thread_id, title) -> Thread`, `archive_thread(thread_id, archived) -> Thread`, `send_message(thread_id, content)`, `interrupt(thread_id)`, `stop_thread(thread_id)`, `resolve_approval(thread_id, approval_id, decision, answers)` (`answers` empty unless the approval has questions), `list_harnesses() -> Vec<HarnessInfo>`, `generate_text(harness, model, prompt) -> String`, `list_skills(harness, project_id) -> Vec<Skill>` (empty from a host that predates 0.14), `refresh_harnesses(harness)` (`None`: all), `sign_in(harness)`, `submit_sign_in_code(harness, code)`, `cancel_sign_in(harness)`, `sign_out(harness)`, `update_harness(harness)` (their results arrive in the `HostStore` as `HarnessUpdated`), `project_icon(project_id) -> Option<Arc<gpui::Image>>` (decoded from base64; `None` when there's no icon, its media type isn't one GPUI draws, it won't decode, or the host predates 0.6 and answers `Unsupported`). `upload_attachment(name, bytes) -> Attachment` (base64-encoded on the background executor, then `UploadAttachment`) and `attachment_image(path) -> Option<Arc<gpui::Image>>` (`GetAttachment`, decoded on the background executor; `None` when its media type isn't one GPUI draws). `search_files(root, query, include_hidden) -> FileMatches` and `list_directory(root, path) -> Vec<DirEntry>` read a project's (or a thread's worktree's) files on the host, for hosts on other devices. The ones without a value return `()`. All take `cx: &App` last.

```rust
let task = Client::for_project(project_id, cx).create_thread(project_id, HarnessId::CLAUDE_CODE, None, false, RunConfig::default(), cx);
```

### Errors

`ClientError` (`Clone`, so it can sit in `ConnectionStatus`): `Disconnected` (the client was stopped before the reply), `Rejected(ProtocolError)` (the handshake), `Command(ProtocolError)` (the host refused the command), `UnexpectedReply`, `Timeout`.

## HostStore

`Entity<HostStore>`, one per `Client`: the host's `HostState` (projects and threads), what the sidebar shows. Views `cx.observe` it to re-render, or `cx.subscribe` to its events.

- `is_loaded()`: whether the first snapshot has arrived, to tell "no projects" from "not loaded yet".
- `projects() -> &[Project]` in the host's order (creation order); `project(id)`.
- `threads(project_id) -> ProjectThreads { active, archived }`: `Vec<&Thread>`s, pinned first (most recently pinned on top), then most recently updated first (`pinned_at`, then `updated_at`, then `created_at`, then ID, all descending).
- `thread(id)`.
- `harness(&id) -> Option<&HarnessInfo>`: a harness, its models and its CLI's status; `harnesses()` all of them, sorted by ID.

### Keeping current

- On every `Welcome` the client subscribes to `Stream::Host`; the host answers with a snapshot, then live events. Until that snapshot arrives the store keeps showing what it had.
- `HostSnapshot` replaces the state, whenever it comes; `HostEvent` goes through `HostState::apply`. Each change notifies and emits one `HostStoreEvent`; an `Unknown` event does neither.

### Events

`HostStoreEvent` carries IDs, so look the value up in the store: `Snapshot` (everything may have changed), `ProjectAdded`/`Updated`/`Removed`, `ThreadCreated`/`Updated`/`Removed`, `HarnessUpdated`. Removing a project also emits `ThreadRemoved` for each of its threads first, since the host only sends `ProjectRemoved`.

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
- Read methods: `thread_id()`, `items()`, `pending_approvals()`, `sessions()`, `active_turn()`, `interrupted_turns()` (IDs of turns that ended with an interrupted outcome), `usage()` (summed over completed turns), `context()` (the latest `ContextUsage`, `None` until the harness reports one), `is_loading()` (true until the first snapshot).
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

All `#[gpui::test]`. Dev-dependencies: `gpui` (`test-support`), [`host`](host.md), [`identity`](identity.md), `serde_json`, `tempfile`.

Unit tests drive the `Client` with a `FakeTransport` that hands out channel pairs, while the test plays the host on the other end and scripts its `HostMessage`s:

- `client.rs`:
  - the handshake; a version mismatch never retrying; any other rejection retrying
  - out-of-order replies; a reply of the wrong variant; timeouts
  - a dropped connection keeping pending requests and resending them under the same ID after the reconnect; backoff doubling to its cap; a failed connect retrying on schedule
  - after a reconnect, the host stream resubscribing and every open thread resubscribing from its `seq`
  - the host stream feeding the `HostStore`: subscribing on welcome, keeping the old state across a reconnect until the new snapshot replaces it
  - `open_thread` sharing one store and sending `Unsubscribe` only when the last handle goes
  - a thread stream feeding its store: a thread opened before connecting subscribes on welcome; snapshot, event and delta; a gap
  - a second host added to `Hosts`: `for_project` finding it by its store (the local client for an unknown ID), and once removed, its requests failing with `Disconnected` and no redial
- `hosts.rs`: copies of a repository grouping once per device (a second clone, a folder outside git, the order and the group's `id`).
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
