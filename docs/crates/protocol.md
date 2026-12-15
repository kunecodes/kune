# protocol

The wire types shared by the host, clients, the relay and any future web client. Pure data: no I/O, no async, no GPUI. Everything the host and a client say to each other is defined here.

## Modules

| Module | Contents |
| --- | --- |
| `ids` | UUIDv7 IDs, `PublicKey`, `Seq`, `Timestamp` |
| `version` | `ProtocolVersion` |
| `model` | Domain types: projects, threads, sessions, items, approvals, usage |
| `event` | `HostEvent`, `ThreadEvent`, `ThreadDelta` |
| `command` | `Command`, `Reply` |
| `error` | `ProtocolError`, `ErrorCode` |
| `message` | `ClientMessage`, `HostMessage`, `Stream` |
| `state` | `HostState`, `ThreadState` and the shared reducer |
| `codec` | `encode`, `decode`, `MAX_FRAME` |
| `relay` | `RelayFrame` binary format and Noise constants |
| `pairing` | `PairingCode`, `PairingSecret`, `PairedDevice` |

The common types are re-exported at the crate root.

## IDs and basics

- `DeviceId`, `ProjectId`, `ThreadId`, `SessionId`, `TurnId`, `ItemId`, `ApprovalId`, `RequestId`: UUIDv7 newtypes made by `define_id!`. `generate()`, `const from_uuid()` (for loading from SQLite and for tests), `as_uuid()`. Serialized as the hyphenated UUID string; `Debug` is `ThreadId(…)`.
- `PublicKey`: raw 32-byte X25519 key. `from_bytes`, `as_bytes`; `Display`, `FromStr` and serde use lowercase hex.
- `Seq(u64)`: position in a stream. The first event is `Seq(1)`; `Seq::ZERO` means none yet. `next()`.
- `Timestamp(i64)`: unix millis. `now()`.
- `ProtocolVersion { major, minor }`, `CURRENT = 0.12`. `is_compatible` only compares majors; `check` returns the `VersionMismatch` error the host puts in `Rejected`.

## Model

- `HostPath(String)`: a path on the host. Not a `PathBuf`, since the host may run a different OS than the client. On the host itself, `as_path()` gives it as a native `Path` and `From<&Path>` makes one.
- `DEFAULT_THREAD_TITLE` (`"New thread"`): the title the host gives a thread created without one. Clients compare against it to auto-title a thread from its first message.
- `HarnessId`: string newtype with `CLAUDE_CODE`, `CODEX`, `RAW_PTY` (`"claude_code"`, `"codex"`, `"raw_pty"`). Not an enum, so a newer host can offer harnesses an older client doesn't know.
- `HarnessInfo { id, name, available, version, models, default_model, access }`: `models` (`ModelInfo { id, label, description, efforts, fast_mode }`, newest and most used first) is empty for a harness without a choice. `access` is the `Access` levels it offers, most careful first (the first is the default). `.model(&config)` is the model a config runs on (its pick, else the default, else the first); `.fit(&config)` makes a config valid for the harness: a model it has, an effort that model takes (else `ModelInfo::default_effort`: High, else Medium, else its first), fast mode only where offered, an access level it offers (else its first); the model fields unchanged without models, the access unchanged without levels.
- `Access`: how much the agent may do without asking, in Kune's terms; each harness maps the levels it offers onto its own modes. `Supervised` (asks before edits and commands), `AcceptEdits` (edits without asking), `Auto` (the harness decides what's safe, asks for the rest), `FullAccess` (never asks); `"supervised"`, `"accept_edits"`, `"auto"`, `"full_access"`, anything else `Unknown`. No plan mode.
- `Effort`: `Low`, `Medium`, `High`, `XHigh`, `Max` (`"low"` … `"xhigh"`, `"max"`, as the CLIs spell them; `as_str()`).
- `RunConfig { model, effort, fast_mode, access }` (`#[serde(default)]`): what a thread's sessions run on; unset fields leave it to the harness. `.needs_restart(&other)`: whether a session started with one has to restart to run the other (model, effort or fast mode differ); an access change applies to a live session.
- `ProjectIcon { media_type, data }`: an image file from a project's folder (favicon, logo, app icon); `data` is base64.
- `FolderListing { path, parent, folders }`: a folder on the host (`HostPath`s in the host's own form, whatever this device uses), its parent (`None` at a root) and the names of the folders in it, sorted, hidden ones left out. For picking a project root on another device.
- `Project`, `Thread` (+ `Worktree`, `ThreadStatus`, and its `config: RunConfig`), `Session` (+ `EndReason`). `Session::harness_session_id` is the harness's own ID, e.g. Claude's `--resume` ID.
- `Item { id, session_id, turn_id, status, created_at, completed_at, kind }`: one timeline entry. `completed_at` is set by the host when the item completes (`None` while in progress, for items an ended session cut short, and for items stored before 0.3); it's left out of the JSON when `None`. `Item::new(session_id, turn_id, status, kind)` makes one with a fresh ID, created now. `ItemKind`: `UserMessage { content }`, `AssistantMessage { text }`, `Reasoning { text }`, `ToolCall(ToolCall)`, `Error { message }`.
- `ToolCall { name, title, tool: ToolKind, input, output }`. `ToolKind` is the UI category; unknown kinds decode to `Other`.
- `ContentBlock`: `Text`, `Image { media_type, data }` (base64), `FileRef { path }`, `Attachment(Attachment)`.
- `Attachment { kind, name, path, media_type, size }`: a file attached to a message, stored on the host by `UploadAttachment`. `path` is the host's copy, `name` the original file's. `AttachmentKind`: `Image` (the types models take as images, `AttachmentKind::IMAGE_TYPES`: PNG, JPEG, GIF, WebP; `AttachmentKind::of(media_type)`), `File`. `MAX_ATTACHMENT` (10 MiB): the most one may be, so its base64 fits a frame.
- `Approval`, `ApprovalDecision`, `TurnOutcome`.
- `Usage`: token counts and optional `cost_usd`, with `AddAssign` for totals.

## Streams

- **Host stream** (`HostEvent`): the sidebar. `ProjectAdded`/`Updated`/`Removed`, `ThreadCreated`/`Updated`/`Removed`. Updates carry the whole `Project` or `Thread`. No `Seq`: subscribing gets a `HostSnapshot`, then live events.
- **Thread stream** (`ThreadEvent`), one per thread and persisted with its `Seq`: `SessionStarted`/`Ended`, `TurnStarted`/`Completed`, `ItemStarted`/`Completed`, `ApprovalRequested`/`Resolved`. The `Seq` is per thread, not per session, so one thread's history is one ordered log across harness restarts.
- **Deltas** (`ThreadDelta`): `Text { item_id, text }` and `ToolOutput { item_id, chunk }`. Ephemeral: no `Seq`, never stored. The `ItemCompleted` that follows has the full content.

## Messages

- `ClientMessage`: `Hello`, `Request { id, command }`, `Subscribe { stream, since }`, `Unsubscribe { stream }`, `Ping`, `Pair { secret, name }`.
- `HostMessage`: `Welcome`, `Rejected { error }`, `Response { id, result }`, `HostSnapshot`/`HostEvent`, `ThreadSnapshot`/`ThreadEvent`/`ThreadDelta`, `Pong`, `Paired { host_name }`. Host and thread streams have separate variants, so a `HostEvent` can't go out on a thread stream.
- `Response.result` is `{"ok": reply}` or `{"error": {code, message}}`.
- `Stream`: `Host` or `Thread { thread_id }`.

### Handshake

1. The client sends `Hello` first.
2. The host answers `Welcome`, or `Rejected` and closes. A major version mismatch is `Rejected` with `VersionMismatch` (`ProtocolVersion::check`). Over the relay, a device that isn't paired, or whose `Hello` names another device than the one its Noise key proves, is `Rejected` with `Unauthorized`; the host can also send that mid-connection when the device is unpaired.

### Pairing

A host shows a `PairingCode`; a device that has it pairs over the relay. `PairingCode { host_id, host_key, secret }` is `kune-pair:` followed by the 64 bytes (host ID, X25519 key, 16-byte `PairingSecret`) in unpadded base64url; `FromStr` trims whitespace and fails with `PairingCodeError::Prefix` or `Encoding`. The device reaches `host_id` with a Noise handshake to `host_key`, so the code also tells it which key to trust, then sends `Pair { secret, name }` instead of `Hello`. The host answers `Paired { host_name }` and closes, or `Rejected` (`Unauthorized`) for a wrong, expired or used secret. Each side stores the other as a `PairedDevice { id, name, public_key, paired_at }`. `PairingSecret` serializes as hex, compares in constant time (`matches`), and leaves itself out of `Debug`.

### Subscribing and replay

- Host stream: `since` is ignored. The host sends a `HostSnapshot`, then every `HostEvent` after it. A client always gets a fresh snapshot when it reconnects, and the host can send another one mid-stream (e.g. the client fell behind); each snapshot replaces everything.
- Thread streams: `since: Some(n)` makes the host replay the events after `n` if it still has them; otherwise it sends a snapshot first. `None` always gets a snapshot. Live events follow either way.
- Deltas aren't stored, so replaying events can't rebuild the text of an item still in progress. The host should send a snapshot instead of a replay when the thread has an in-progress item.
- Clients apply each thread event with `apply`; a `Gap` means they missed something and should resubscribe with `since: Some(state.seq)`.

### Commands

`CreateProject`, `RemoveProject`, `GetProjectIcon { project_id }`, `CreateThread { project_id, harness, title, worktree, config }`, `SetThreadConfig { thread_id, config }`, `RenameThread`, `ArchiveThread`, `SendMessage`, `Interrupt`, `StopThread`, `ResolveApproval`, `ListHarnesses`, `UploadAttachment { name, data }` (base64), `GetAttachment { path }`, `GenerateText { harness, model, prompt }` (a one-off answer outside any thread; `model: None` is the harness default), `ListFolders { path }` (`Option<HostPath>`; `None` is the home folder), `ListPairedDevices` (only from this device). `Reply`: `Ok`, `Project { project }`, `Thread { thread }`, `Harnesses { harnesses }`, `ProjectIcon { icon: Option<ProjectIcon> }`, `Attachment { attachment }`, `AttachmentData { media_type, data }` (base64), `Text { text }`, `Folders { listing }`, `PairedDevices { devices }`. Errors are `ProtocolError { code, message }` (a `thiserror` error) with `ErrorCode`: `NotFound`, `InvalidRequest`, `InvalidState`, `Unsupported`, `VersionMismatch`, `Unauthorized` (the connection isn't from a paired device), `Internal`. The host answers `Command::Unknown` with `Unsupported`.

### Version history

- **0.4**: `Thread.config`, `CreateThread.config` and `HostState.harnesses` (all `#[serde(default)]`), `HarnessInfo.models` / `default_model` (`#[serde(default)]`), `Command::SetThreadConfig`.
- **0.5**: `RunConfig.access` and `HarnessInfo.access` (`#[serde(default)]`), `Access`.
- **0.6**: `Command::GetProjectIcon`, `Reply::ProjectIcon`, `ProjectIcon`. An older host answers `Unsupported`.
- **0.7**: `ContentBlock::Attachment`, `Attachment`, `AttachmentKind`, `Command::UploadAttachment` / `GetAttachment`, `Reply::Attachment` / `AttachmentData`. An older host answers `Unsupported`; an older client reads an attachment block as `Unknown`.
- **0.9**: `ErrorCode::Unauthorized`. An older client reads it as `Unknown` (and retries).
- **0.10**: `ClientMessage::Pair`, `HostMessage::Paired`, `PairingCode`, `PairedDevice`. An older host turns an unpaired device away (`Unauthorized`) before it can send `Pair`.
- **0.11**: `Command::ListFolders`, `Reply::Folders`, `FolderListing`. An older host answers `Unsupported`.
- **0.12**: `Command::ListPairedDevices`, `Reply::PairedDevices`. For the app to reach paired devices while `kune-host` owns the host. An older host answers `Unsupported`.
- **0.8**: `Command::GenerateText { harness, model, prompt }`, `Reply::Text { text }`. An older host answers `Unsupported`.
- **0.3**: `Item.completed_at` (`#[serde(default)]`).
- **0.2**: `CreateThread.worktree` (`#[serde(default)]`, so a 0.1 client's request means `false`: run in the project folder).

## Forward compatibility

- Enums with data use `#[serde(tag = "type", rename_all = "snake_case")]`; unit-only enums are snake_case strings.
- Every enum a peer receives has an `#[serde(other)] Unknown` variant (`ToolKind` uses `Other`), so messages from a newer peer with the same major version still decode. Unknown fields are ignored.
- Only struct or newtype-of-struct variants. A newtype wrapping another tagged enum (or a `Vec`) clashes with the `"type"` key or can't be serialized; wrap it in a struct field instead (`Reply::Harnesses { harnesses }`). A struct used as a newtype variant must never get a field named `type`.
- An `Unknown` thread event still advances the stream's `Seq`.
- `tests/wire.rs` pins the JSON of the main messages. If one of those tests fails, the wire format changed.

## State and reducer

`HostState { projects, threads, harnesses }` and `ThreadState { thread_id, seq, sessions, items, pending_approvals, active_turn, usage }` are both the client's model and the snapshots the host sends. The host and clients run the same code:

- `HostState::apply(&event)`: applies the event as it is. `harnesses` comes only with a snapshot; no event changes it.
- `ThreadState::apply(seq, &event) -> Result<(), Gap>`: `seq <= self.seq` is a duplicate and is ignored; `self.seq + 1` is applied; anything else returns `Gap { expected, got }` and leaves the state alone.
- `ThreadState::new(thread_id)`, `ThreadState::apply_delta(&delta) -> bool`: appends to the matching item if it's in progress and of the right kind (text to an assistant message or reasoning item, chunks to a tool call's `output`). Deltas for unknown or finished items are dropped.
- Rules:
  - `ItemStarted`/`ItemCompleted` replace the item with the same ID, or append it. Same for sessions, approvals, projects and threads.
  - `SessionEnded` sets the session's `ended_at` and `end_reason`, marks its in-progress items `Interrupted`, drops its pending approvals, and clears `active_turn` if it belonged to that session.
  - `TurnCompleted` adds its usage to `usage` and clears `active_turn` if it's the same turn.
  - `ApprovalResolved` removes the approval from `pending_approvals`.
  - `ProjectRemoved` also removes the project's threads.
  - Lookups search from the end, since recent entries are the ones that change.

## Codec

`encode(&T) -> Result<Vec<u8>, CodecError>` and `decode(&[u8]) -> Result<T, CodecError>`. JSON for now; callers only use these two, so the format can change. Both fail with `CodecError::TooLarge` above `MAX_FRAME` (16 MiB). Framing belongs to each transport.

## Relay format

The relay (`server/`) only reads the binary header; the payload is Noise ciphertext. Each frame is one binary WebSocket message. A device's side of it (socket, handshake, sealing and opening) is the [`relay`](relay.md) crate.

```text
version: u8 | kind: u8 | to: [u8; 16] | from: [u8; 16] | payload…
```

- `RELAY_VERSION = 1`, `HEADER_LEN = 34`. `to` and `from` are the `DeviceId` UUID bytes.
- `FrameKind`: `Handshake = 1`, `Chunk = 2`, `Final = 3`, `Close = 4`.
- `RelayFrame::encode()`/`decode()`, failing with `RelayError` (`TooShort`, `UnsupportedVersion`, `UnknownKind`, `PayloadTooLarge` above `NOISE_MAX_MESSAGE`).
- `NOISE_PATTERN = "Noise_IK_25519_ChaChaPoly_BLAKE2s"`, using the static keys from [`identity`](identity.md). `NOISE_MAX_MESSAGE = 65535`, `NOISE_MAX_PLAINTEXT = 65519`.
- A Noise message is at most 64 KiB, so `split_message(&bytes)` splits an encoded message into `Chunk` pieces ending with a `Final`; each piece is encrypted into one frame. The receiver decrypts and concatenates until `Final`.
- Session: the client sends the IK first message in a `Handshake` frame, the host answers with one (or a `Close` to refuse), then both send `Chunk` / `Final` frames. Either side ends it with a `Close`.
- The relay must check that `from` is the device that logged in on that connection.

### Relay login

Before any frame, the relay and a device exchange text messages, `LoginMessage` (`{"type": …}`, `Unknown` for anything else): the relay's `Challenge { nonce }` (`LOGIN_NONCE_LEN = 32` bytes, hex), the device's `Login { device_id, public_key, signature }` (signature hex), and the relay's `Welcome`. The device signs `login_payload(nonce, device_id)`: `LOGIN_CONTEXT` (`"kune relay login v1\0"`) ‖ nonce ‖ the device ID's 16 bytes, with XEdDSA ([`relay::xeddsa`](relay.md#xeddsa)). The relay refuses by closing with `LOGIN_REFUSED` (`4001`) and a reason, and closes a connection a newer login of the same device replaces with `LOGIN_REPLACED` (`4002`). See [server](../server.md#login).

`tests/noise.rs` runs an IK handshake between two `identity`-style keys and sends a small and a 200 KB `ClientMessage` through encrypt → split → frame → unframe → decrypt → decode.

## Dependencies

`serde`, `serde_json`, `uuid` (`v7`, `serde`), `thiserror`, `hex`, `base64` (pairing codes). Dev: `snow`, `x25519-dalek`.
