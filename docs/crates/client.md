# client

The one layer between the GPUI views and the host. It does the handshake, sends requests and matches up their replies, and keeps the host and thread states current with `protocol`'s reducer, exposing them as GPUI entities that notify on change. Views never touch channels, the host or processes.

It depends on `protocol` and GPUI, not on `host`: a remote client won't embed a host, so the glue between the two lives in the `kune` binary. It's GPUI-only on purpose; a web or mobile client would be written in another language anyway.

`tokio` is only used for its `sync` channels, which don't need a tokio runtime, so everything runs on GPUI's executor.

## Modules

| Module | Contents |
| --- | --- |
| `transport` | The client's end of a connection |
| `client` | `Client`, `HostInfo`, `ClientInfo`, `ConnectionStatus`: one host's connection: the handshake, reconnecting, request/reply matching, subscriptions and routing stream messages to the stores |
| `hosts` | `Hosts`, `init`, `ThreadRef`, `ProjectRef`: every host this app has a `Client` for, and IDs that say which host they belong to |
| `host_store` | `HostStore`, `HostStoreEvent`, `ProjectThreads`: the host stream's state, for the sidebar |
| `thread_store` | `ThreadStore`, `ThreadStoreEvent`: one open thread's stream state |
| `files` | `FileWatch`, `FilesChanged`, `FileMatches` |
| `git` | `GitWatch`, `Branches` |
| `error` | `TransportError`, `ClientError` |

## Transport

- `Connection { tx: mpsc::Sender<ClientMessage>, rx: mpsc::Receiver<HostMessage> }`: the same shape as `host::Connection`, so the in-process transport (`InProcessTransport` in the `kune` binary, which is the only crate that knows both; see [kune](kune.md#local-host)) just moves the fields across.
- `Transport: 'static` with `connect(&self) -> BoxFuture<'static, Result<Connection, TransportError>>`. Transports that need framing, encoding or Noise encryption (a local socket, WebSocket, the relay) do it all inside `connect` and hand back the same pair of channels, so nothing past the transport changes.
- `TransportError::Io` for when the host can't be reached (retried), `TransportError::Refused(Refusal)` for when trying again can't help until something changes: `SignedOut`, `PairingRequired`, `Revoked`, `IdentityChanged`, `IncomingDisabled`, `Incompatible`. Each `Refusal` displays as the end of "Couldn't reach it: …" (e.g. "it needs to be paired again").
- `keepalive(&self) -> Option<Duration>` (default `None`): how long a connection may stay quiet before the client pings the host. Over the relay a dead connection can go unnoticed; in-process it can't.

## Client

A `Client` talks to one host. There's one per host in [Hosts](#hosts), this device's own first.

- `client::init(HostInfo { id, name, local: true }, transport, ClientInfo { device_id, name, version }, cx) -> Client`: call once at startup with this device's own host. Sets the `Hosts` global with its client and starts that client's connection loop with `cx.spawn`, so everything runs on the main thread.
- `Client::local(cx) -> Client`: this device's own host's client. A cheap handle (an `Rc`), so `Client::local(cx).create_project(root, None, cx)` works with `&mut App`. For what is always local: adding projects, the providers settings, the text generation model's harness list.
- `Client::for_host(host_id, cx) -> Option<Client>`: the client for that host, `None` if `Hosts` doesn't have it (removed, or never added).
- `client.host() -> &HostInfo` (`id`, `name`, `local`), `host_id()`, `is_local()`; `thread_ref(thread_id)` and `project_ref(project_id)` put the host's ID on an ID.
- Anything that acts on a thread or project holds the `Client` it came from (a `ThreadView` keeps its own) or looks it up by the ref's host, never "the active host": a reply or event for one host can't reach another's view.
- `client.status()` is an `Entity<ConnectionStatus>` that notifies on every change: `Connecting`, `Connected { host_id, host_name }`, `Reconnecting { attempt, reason }` (`reason`: the transport's error when it couldn't connect at all, `None` after a session ended), `Disconnected { error }`.
- `client.host_store()`: the `Entity<HostStore>` (see [HostStore](#hoststore)).
- `client.open_thread(thread_id, cx) -> Entity<ThreadStore>` (see [ThreadStore](#threadstore)).
- `client.watch_files(root, cx) -> Entity<FileWatch>`: changes under a `FileRoot` on the host, shared like `open_thread`: the first watch of a root subscribes to its `Stream::Files`, and dropping the last handle unsubscribes. It emits `FilesChanged { paths, rescan }` for each `HostMessage::FilesChanged`, and `rescan: true` after every reconnect (it resubscribes then), since changes while disconnected go unreported.
- `client.watch_git(root, cx) -> Entity<GitWatch>`: the head of the folder at `root`, shared the same way over `Stream::Git`. `.head() -> Option<&GitHead>` (`None` until the host says, outside a repository, and from a host before 0.26); it notifies on every change and keeps the last one while disconnected.
- `client.load_thread(thread_id, cx) -> Task<Result<Entity<ThreadStore>, ClientError>>`: `open_thread`, resolved once the snapshot is in (right away if the store is already loaded). `Disconnected` at once while not connected, `Timeout` after 30s without a snapshot. For one-off reads of a thread that isn't open (the sidebar's menu); drop the store when done so the stream unsubscribes.

### Connecting

1. `transport.connect()`, then `Hello` with `ProtocolVersion::CURRENT` and the `ClientInfo`. Requests can be sent from here on; the host handles them after the handshake.
2. `Welcome` sets `Connected` and subscribes to the host stream (`since: None`) and to every open thread with `since: Some(store.seq)`, or `None` for a thread store that hasn't had its first snapshot (`Some(Seq::ZERO)` would get a full replay, which an unloaded store ignores). `Rejected` sets `Disconnected { error: Rejected(..) }`.
3. When the connection closes or can't be made, pending requests fail with `Disconnected`, the status goes to `Reconnecting { attempt, reason }`, and it calls `transport.connect()` again after a backoff (0.5 s doubling up to 10 s; the first attempt after a working connection waits 0.5 s). After the next `Welcome` every subscription is renewed (step 2): the host stream starts over with a fresh snapshot, and threads go by the host's replay rules (a `since` it can't replay from gets a snapshot). A rejection sets `Disconnected { Rejected(..) }` and retries after 0.5 s, except `VersionMismatch`. A refusal from the transport sets `Disconnected { Refused(..) }`. Those two wait for `reconnect_now` instead of retrying.
   - `client.reconnect_now()`: cuts a backoff short, or tries again after a refusal or `VersionMismatch`, now. A no-op while connected. The [devices](devices.md) crate calls it when a host may be reachable again (the relay ready again, the host back online, paired again).
   - Keepalive: with `transport.keepalive()` `Some(quiet)`, a connection that's heard nothing for `quiet` sends a `Ping`; nothing back within 10 s ends it with the reason "the host stopped answering", and it reconnects. Any message counts as an answer.
4. The read loop takes the message it's woken for plus whatever else is already queued (up to 256) and applies them in arrival order inside one `cx.update`, so each entity notifies (and its observers run) once per batch. `Welcome` and `Rejected` end a batch's run: the messages before them are applied first, then `Welcome` does its awaiting work (subscriptions). `HostSnapshot`/`HostEvent` go to the `HostStore`, `ThreadSnapshot`/`ThreadEvent`/`ThreadDelta` to that thread's store if it's open (dropped otherwise), and a thread gap's resubscription is sent after the run it arrived in, with the `since` taken at the gap.

### Requests

- `request(Command, cx) -> Task<Result<Reply, ClientError>>`: a fresh `RequestId`, a pending `oneshot`, and a 30 s timeout that counts from the call. Replies are matched only by `RequestId`, so they can arrive in any order and before or after the events their command caused. A late reply after a timeout is logged and dropped.
- Typed helpers convert the `Reply`, failing with `UnexpectedReply` when it's the wrong variant: `create_project(root, name) -> Project`, `remove_project(project_id)`, `create_thread(project_id, harness, thread_id, worktree, config) -> Thread` (`thread_id`: `Some` makes a retry give back the same thread), `set_thread_config(thread_id, config) -> Thread`, `rename_thread(thread_id, title) -> Thread`, `archive_thread(thread_id, archived) -> Thread`, `prepare_session(thread_id, new, suggest)` (starts the agent while the message is written; `new` for a thread that doesn't exist yet), `send_message(thread_id, content, message_id, steer, suggest)` (`message_id`: `Some` makes a retry a no-op once the host has it; `steer`: into the running turn; `suggest`: have the agent guess the next message after it), `interrupt(thread_id, take_back)` (`take_back`: withdraw the turn and its message if the agent hasn't answered), `stop_thread(thread_id)`, `resolve_approval(thread_id, approval_id, decision, answers)` (`answers` empty unless the approval has questions), `provide_secret(thread_id, approval_id, secret)` (for one that asks for a secret), `list_harnesses() -> Vec<HarnessInfo>`, `generate_text(harness, model, prompt) -> String`, `list_skills(harness, project_id) -> Vec<Skill>` (empty from a host that predates 0.14), the file commands on a `FileRoot` (paths relative, `/` between names): `list_directory(root, path) -> Vec<DirEntry>`, `search_files(root, query, show_hidden) -> FileMatches` (`{ matches, truncated, incomplete }`), `create_entry(root, path, directory)`, `rename_entry(root, path, name)`, `trash_entry(root, path)`, the branches of a `FileRoot`: `list_branches(root) -> Branches` (`{ head, branches }`), `switch_branch(root, name, remote)`, `create_branch(root, name)`, then `browse_folders(path) -> Folders` (`Folders { path, parent, folders, roots }`: the folders in `path` on the host, its home with `None`; `roots` are its drives on Windows, `/` elsewhere, empty from an older host; the folder browser shows them going up from a drive), `refresh_harnesses(harness)` (`None`: all), `sign_in(harness)`, `submit_sign_in_code(harness, code)`, `cancel_sign_in(harness)`, `sign_out(harness)`, `update_harness(harness)` (their results arrive in the `HostStore` as `HarnessUpdated`), `project_icon(project_id) -> Option<Arc<gpui::Image>>` (decoded from base64; `None` when there's no icon, its media type isn't one GPUI draws, it won't decode, or the host predates 0.6 and answers `Unsupported`). `upload_attachment(name, bytes) -> Attachment` (base64-encoded on the background executor, then `UploadAttachment`) and `linked_image(root, link) -> Option<LinkedImage { image, width, height }>` (a file an agent's markdown links to), `attachment_image(path) -> Option<Arc<gpui::Image>>` (`GetAttachment`, decoded on the background executor; `None` when its media type isn't one GPUI draws). The ones without a value return `()`. All take `cx: &App` last.

```rust
let task = client.create_thread(project_id, HarnessId::CLAUDE_CODE, None, false, RunConfig::default(), cx);
```

### Errors

`ClientError` (`Clone`, so it can sit in `ConnectionStatus`): `Disconnected` (no connection, or it dropped before the reply), `Rejected(ProtocolError)` (the handshake), `Refused(Refusal)` (the transport, see [Transport](#transport)), `Command(ProtocolError)` (the host refused the command), `UnexpectedReply`, `Timeout`.

## Hosts

`Entity<Hosts>`, a GPUI global set by `client::init`: a `Client` per host, this device's own first, then the others in the order they were added. Notifies when one is added or removed; views that show every host (the sidebar, the workspace, archived threads) observe it and follow each host's `HostStore` themselves.

- `Hosts::global(cx) -> Entity<Hosts>`.
- `local() -> &Client`, `get(host_id) -> Option<&Client>`, `clients()` in order.
- `add(HostInfo, transport, cx) -> Client`: starts a client for another host (replacing one it already has). The relay transport will add remote hosts here; for now only the debug second host does (see [kune](kune.md#local-host)).
- `remove(host_id, cx)`: drops that host's client: its connection loop stops, and stores and views still holding it see no more updates. This device's own host can't be removed.
- `ThreadRef { host, thread }` and `ProjectRef { host, project }`: `Copy`, `Hash`, `Ord`, shown as `host/id`. Everything that names a thread or project across hosts (tabs, sidebar rows, saved tabs) uses them, since IDs from two hosts are separate namespaces.

## HostStore

`Entity<HostStore>`, owned by the `Client`: the host's `HostState` (projects and threads), what the sidebar shows. Views `cx.observe` it to re-render, or `cx.subscribe` to its events.

- `is_loaded()`: whether the first snapshot has arrived, to tell "no projects" from "not loaded yet".
- `projects() -> &[Project]` in the host's order (creation order); `project(id)`.
- `threads(project_id) -> ProjectThreads { active, archived }`: `Vec<&Thread>`s, pinned first (most recently pinned on top), then most recently updated first (`pinned_at`, then `updated_at`, then `created_at`, then ID, all descending).
- `thread(id)`; `all_threads()`: every project's, in no particular order.
- `children(id)`: the threads `id`'s agent started (their `parent` is `id`).
- `status(&thread)`: the status to show: `AwaitingApproval` for a running thread with a child (not archived) awaiting approval, since its approvals show on the parent too; else its own. The sidebar's rows and hover card and the tabs use it.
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
- Read methods: `thread_id()`, `items()`, `pending_approvals()`, `sessions()`, `active_turn()`, `interrupted_turns()` (IDs of turns that ended with an interrupted outcome), `unanswered(turn_id)` (the last turn's message, while the agent has shown nothing for it), `usage()` (summed over completed turns), `context()` (the latest `ContextUsage`, `None` until the harness reports one), `suggestion()` (the agent's guess at the next message, after its last turn), `is_loading()` (true until the first snapshot), `subagents()` / `subagent(call)` (a `SubagentState`: how it's doing and its own items), `subagent_call(call)` (the `ToolCall` that started it, the thread's or another subagent's).
- Applies `ThreadSnapshot`, `ThreadEvent` (`ThreadState::apply`) and `ThreadDelta` (`apply_delta`). A `Gap` resubscribes with `since: Some(state.seq)` (the host replaces the old subscription); further gaps are ignored until an event applies or a snapshot arrives, since events still in flight from the old subscription would gap too. Events before the first snapshot are ignored: a snapshot is on its way, and anything earlier is left over from an older subscription.
- Every change calls `cx.notify()`, including once per delta. Within a read-loop batch (see step 4 of the connection loop) GPUI merges them so observers run once per batch.

### Events

`ThreadStoreEvent` is shaped for `ListState::splice`, so a streaming message re-measures one row instead of the whole list:

- `Reset` after a snapshot.
- `ItemsInserted { range }` when an `ItemStarted`/`ItemCompleted` appends.
- `ItemChanged { index }` when one replaces an existing item, for each delta that changed an item, and for each in-progress item a `SessionEnded` interrupts.
- `ItemsRemoved { range }` when a `TurnWithdrawn` takes a turn's items.
- `Subagent { call, change: SubagentChange }` for a subagent: `Status` when it starts, finishes or starts again, or `ItemsInserted { range }` / `ItemChanged { index }` into its own items. The others are only ever about the thread's.

Indices are found from the end of `items()`, like the reducer, so streaming stays cheap. Changes to approvals, turns, sessions and usage only notify.

```rust
cx.subscribe(&store, |this, _, event, cx| match event {
    ThreadStoreEvent::Reset => this.list.reset(count),
    ThreadStoreEvent::ItemsInserted { range } => this.list.splice(range.start..range.start, range.len()),
    ThreadStoreEvent::ItemChanged { index } => this.list.splice(*index..*index + 1, 1),
    ThreadStoreEvent::Subagent { .. } => {}
})
.detach();
```

## Tests

All `#[gpui::test]`. Dev-dependencies: `gpui` (`test-support`), [`host`](host.md), [`identity`](identity.md), `serde_json`, `tempfile`.

Unit tests drive the `Client` with a `FakeTransport` that hands out channel pairs, while the test plays the host on the other end and scripts its `HostMessage`s:

- `client.rs`:
  - the handshake; a version mismatch never retrying; any other rejection retrying
  - out-of-order replies; a reply of the wrong variant; timeouts
  - a dropped connection failing pending requests; backoff doubling to its cap; a failed connect retrying on schedule
  - a quiet host getting pinged, and one that never answers dropped; a refusal waiting for `reconnect_now`; `reconnect_now` cutting a backoff short
  - after a reconnect, the host stream resubscribing and every open thread resubscribing from its `seq`
  - the host stream feeding the `HostStore`: subscribing on welcome, keeping the old state across a reconnect until the new snapshot replaces it
  - `open_thread` sharing one store and sending `Unsubscribe` only when the last handle goes
  - `watch_files` sharing one watch, passing on `FilesChanged`, resubscribing with a `rescan` after a reconnect, and unsubscribing when the last handle goes
  - `watch_git` keeping the last head through a reconnect and resubscribing
  - a thread stream feeding its store: a thread opened before connecting subscribes on welcome; snapshot, event and delta; a gap
- `host_store.rs`: the read methods' sorting; events applying and emitting, including a removed project's threads; a later snapshot replacing everything.
- `thread_store.rs`:
  - loading
  - the splice events for inserts, updates and deltas (none for a finished item)
  - deltas to two streaming items getting their own indices
  - a session ending
  - a subagent's events naming it, with indices into its own items
  - resubscribing once per gap

Integration tests (`tests/host.rs`) run the `Client` against a real `Host` with a `FakeHarness`, over an in-process transport like the app's:

- a message reaching the `ThreadStore` (the user message and the streamed reply, completed, one session), the thread going back to `Idle`, and a second `open_thread` sharing the store
- with a holding `FakeHarness`: the thread `Running` mid-turn, `interrupt` ending the turn with the message `Interrupted`, and `stop_thread` ending the session as `Stopped`

Two hosts at once are tested in [workspace](workspace.md#tests).
