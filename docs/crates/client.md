# client

The only layer between the GPUI views and the hosts: handshake, reconnects, request and reply matching, and each host's and thread's state as GPUI entities. It depends on [`protocol`](protocol.md), not `host`; `crates/kune/src/local_host.rs` joins them.

## Map

| File | Holds |
| --- | --- |
| `src/client.rs` | `Client`, a cheap handle to one host: the connection loop, and a typed method per command. `ConnectionStatus`, `HostInfo`, `ClientInfo` |
| `src/hosts.rs` | `init`, the `Hosts` global, `ThreadRef`, `ProjectRef` |
| `src/host_store.rs` | `HostStore`: projects, threads, harnesses. `HostStoreEvent`, `ProjectThreads` |
| `src/thread_store.rs` | `ThreadStore`: one thread's timeline, approvals, usage. `ThreadStoreEvent`, `SubagentChange` |
| `src/files.rs` | `FileWatch` with its `FilesChanged` event; `FileMatches`; `FileText`, whose `version` is what `write_file` needs |
| `src/file_links.rs` | `FilePlace`, the file and line in a root that a link in a message (`of_link`), one in a file (`of_document_link`) or a tool's path (`of_path`) means. `None` for anything outside, which can't be opened. `CodePath`: what inline code would name if it's a path. `split_mention`: a pill's path and lines. `under`: a path relative to a root |
| `src/git.rs` | `GitWatch`: the branch checked out in a root; `Branches`; `Commits` and `CommitDetails`, for [`git_history`](git_history.md); `ChangedFiles`, of a turn or a `ChangesScope` |
| `src/terminal.rs` | `Terminal`: a shell on the host. `TerminalEvent` |
| `src/transport.rs` | `Transport`, what a host is reached through, and the `Connection` it makes |
| `src/error.rs` | `TransportError`, `Refusal`, `ClientError` |

Transports live elsewhere: `InProcessTransport` in `kune/src/local_host.rs`, `RelayTransport` in [`devices`](devices.md).

## How it fits together

- `Hosts` has one `Client` per host, this device's own first. `Hosts::add` starts a client's loop and `Hosts::remove` drops it, which ends it.
- A `Client` owns one `HostStore` (`host_store`), always there, and hands out the rest per target: `open_thread` a `ThreadStore`, `watch_files` a `FileWatch`, `watch_git` a `GitWatch`. Callers of the same target share one entity, subscribed while anyone holds it. Drop it when done.
- `open_terminal` always makes a new `Terminal`. It isn't shared, and closes the shell when it's dropped.
- `load_thread` is for one-off reads of a thread that isn't open.
- Commands are methods named after them (`create_thread`, `fork_thread`, `send_message`, …) that return a `Task`. State never comes from a reply: wait for the store.

### Connection

`client.rs: run` loops for the client's life, with `session` for each connection:

1. `Transport::connect` does its own framing and encryption and returns a pair of channels. `session` sends `Hello` and waits for `Welcome`.
2. `subscribe_all` subscribes to the host stream and to everything still open. Threads continue from where they were (`ThreadStore::subscribe_since`).
3. The read loop takes all messages that are waiting and gives them to `apply_run`, which applies them in one update, so entities notify once per batch.
4. When it ends, `disconnect` fails every request still waiting with `ClientError::Disconnected`. Stores keep what they had until the next snapshot.

I/O errors retry with backoff. `run` logs an I/O error or a rejection only when it differs from the last one logged, starting over after a connection that got a welcome. A `Refusal` (signed out, pairing needed, revoked…) or a version mismatch can't be fixed by retrying: the status becomes `Disconnected` and waits for `reconnect_now`.

### Requests

`request` files a oneshot in `pending` under a new `RequestId`, and the matching `Response` completes it; without one it times out. `request_as` also picks the expected `Reply` out, else `UnexpectedReply`. A host's own error arrives as `ClientError::Command` with its `ErrorCode`.

After `Disconnected` or `Timeout` the host may or may not have done it. The client never retries by itself; callers retry with the same `thread_id` or `message_id` (`ThreadView::failed`).

### Terminals

`Terminal::connected` runs after every `Welcome`. While `Opening` it asks the host for the shell (`open`) and keeps what's typed meanwhile in `queued`; while `Open` it subscribes again from `since`. Everything it sends goes through one task (`outgoing`), so input arrives in the order it was typed. What's typed into an open terminal while disconnected is lost.

### Events

Views read a store with `read(cx)`, `cx.observe` it to redraw, and `cx.subscribe` when they must know what changed.

- `HostStoreEvent`: `Snapshot` (anything may have changed: start over), then `ProjectAdded`, `ProjectUpdated`, `ProjectRemoved`, `ThreadCreated`, `ThreadUpdated`, `ThreadRemoved` with IDs, and `HarnessUpdated`. Removing a project sends `ThreadRemoved` for its threads first.
- `ThreadStoreEvent`: `Reset` (a snapshot: rebuild the list), `ItemsInserted`, `ItemChanged`, `ItemsRemoved`, and `Subagent` with a `SubagentChange`. They're shaped for `ListState::splice`, so a streaming message re-measures one row.
- Approvals, turns, sessions, usage and the suggested prompt have no event. They only notify, so observe the store for those.
- `TerminalEvent`: `Output` and `Folder` (where the shell is now), then `Exited`; or `Failed` if there's no shell to be had. A `Terminal` keeps no output, so subscribe when you make it.
- `FilesChanged` names the paths, or says `rescan` when everything has to be read again.

`ThreadStore::is_loading` and `HostStore::is_loaded` tell "nothing there" from "not here yet".

## Changing things

- A new command: a method in `client.rs` through `request_as`, next to its group. If an older host may not know it, turn `Unsupported` into something harmless, as `list_skills` and `project_icon` do. The steps in other crates are in [architecture](../architecture.md#to-do-x-touch).
- A new thread event: `ThreadStore::apply_event` decides which `ThreadStoreEvent` it becomes; by default it only notifies.
- A new stream: `Stream` in `protocol`, an entity like `GitWatch`, a map in `State`, and its part in `subscribe_all` and `apply_run`.
- A new reason to stop retrying: `Refusal` in `error.rs`, whose message the UI shows as it is, and `transport_error` in `crates/devices/src/transport.rs`.

## Gotchas

- Act through the `Client` a thread or project came from (`Client::for_host` with its `ThreadRef` or `ProjectRef`), never "the active host". `Client::local` is for what is always local.
- Only tokio's `sync` channels are used, so it all runs on GPUI's executor. Anything that needs a tokio runtime belongs in the transport.
- A `Transport` whose connection can die unnoticed (the relay) sets `keepalive`; then the client pings, and any message counts as the answer.
- Use `HostStore::status(&thread)`, not `thread.status`: it includes a child's pending approval.
- File changes while disconnected are lost, so a `FileWatch` emits `rescan` after a reconnect.
- `GitWatch::has_commit` is `None` until the host has said. The head stays as it was while disconnected.
- A `Terminal` dropped while `Opening` is closed by `open` once the host has answered: the host handles requests side by side, and could get to the close first.
- On a `Gap` the store resubscribes once (`catching_up`) and ignores events until it has caught up.

## Tests

`cargo test -p client`

- `src/client.rs`: connecting, retries and requests, with `FakeTransport` and `FakeHost`. `thread_store.rs` and `file_links.rs` have their own.
- Against a real `Host`: `crates/thread_view/tests` and `crates/workspace/tests`.
