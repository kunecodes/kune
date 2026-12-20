# client

The only layer between the GPUI views and the hosts: handshake, reconnects, request / reply matching, and host and thread states as GPUI entities, kept current with `protocol`'s reducer. It depends on `protocol`, not `host`; the glue is in [`kune`](kune.md). Only tokio's `sync` channels are used, so it runs on GPUI's executor.

## Hosts

- One `Client` per host in the `Hosts` global, this device's own first. `ThreadRef` / `ProjectRef` name things across hosts.
- Act through the `Client` a thread or project came from, never "the active host". `Client::local` is for what is always local.

## Connection

- A `Transport` does its framing and encryption inside `connect` and returns a pair of channels.
- I/O errors retry with backoff. A `Refusal` or `VersionMismatch` waits for `reconnect_now`.
- Transports whose connection can die unnoticed (the relay) set `keepalive`.
- The client never retries a request by itself; callers retry with the same `thread_id` / `message_id`.
- Messages are applied in batches, so entities notify once per batch.

## Stores

- `open_thread`, `watch_files` and `watch_git` share one entity per target. It stays subscribed while a handle lives, so drop it when done.
- `load_thread` is for one-off reads of a thread that isn't open.
- File changes while disconnected are lost, so a `FileWatch` emits `rescan` after a reconnect.
- Use `HostStore::status(&thread)`, not `thread.status`: it includes a child's pending approval.
- `ThreadStoreEvent`s are shaped for `ListState::splice`, so a streaming message re-measures one row.
