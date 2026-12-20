# protocol

The wire types shared by host, clients and relay. Pure data: no I/O, async or GPUI.

## Compatibility

- Peers with the same major version must understand each other. Bump the minor for every addition.
- New fields: `#[serde(default)]`, skipped when empty. Every enum a peer receives has an `#[serde(other)] Unknown` (`ToolKind`: `Other`).
- An older host answers unknown commands `Unsupported`; clients must cope.
- Enums with data are tagged by `type`. Use struct variants only: a newtype around a tagged enum or a `Vec` fails, and a struct in a newtype variant must never have a field named `type`.
- `tests/wire.rs` pins the JSON. If it fails, the wire format changed.

## Streams

- Host stream: a snapshot, then live events; no `Seq`. A new snapshot can come any time and replaces everything.
- Thread streams are numbered per thread, not per session. `since` replays from there, or gets a snapshot. On a `Gap`, resubscribe with `since: state.seq`.
- Deltas are never stored; the `ItemCompleted` after them has the full content.
- `ThreadState` and `HostState` are both the snapshots and the client's model; host and clients run the same reducer (`state`).
- Subagents' items live in their own `SubagentState`, never among the thread's.

## Conventions

- `HarnessId` is a string and `HostPath` isn't a `PathBuf`: the other side may know more harnesses or run another OS.
- File commands take paths relative to a `FileRoot`, with `/` between names.
- `thread_id` in `CreateThread` and `message_id` in `SendMessage` make retries safe after a lost reply.
- An `Approval` with `questions` or `secret` isn't asking for permission. `Secret` leaves its value out of `Debug`.
- `HarnessInfo::fit` makes any `RunConfig` valid for a harness.
- `MAX_ATTACHMENT` is sized so its base64 fits `MAX_FRAME`.

## Relay

Binary WebSocket messages are `RelayFrame`s, text ones `RelayControl`s. The relay reads only the header ([server](../server.md) parses it too; change both):

```text
version: u8 = 2 | kind: u8 | flags: u8 | reserved: u8 = 0 | peer: [u8; 16] | channel: u64 BE | payload…
```

- The sender sets `peer` to the destination; the relay overwrites it with the authenticated sender.
- A channel is `(peer, channel, initiator)`, so both directions can use one ID.
- In JSON a `ChannelId` is 16 hex digits: a u64 doesn't survive JavaScript numbers.
- Noise IK, with the controller as initiator. The prologue binds account, both devices and channel, so a misrouted handshake fails.
- IK's first message can be replayed: admit nobody before the initiator's first transport message decrypts.
- A new presence `epoch` means every channel with that device is gone.
