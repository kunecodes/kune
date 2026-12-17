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

The common types are re-exported at the crate root.

## IDs and basics

- `DeviceId`, `ProjectId`, `ThreadId`, `SessionId`, `TurnId`, `ItemId`, `ApprovalId`, `RequestId`: UUIDv7 newtypes made by `define_id!`. `generate()`, `const from_uuid()` (for loading from SQLite and for tests), `as_uuid()`. Serialized as the hyphenated UUID string; `Debug` is `ThreadId(…)`.
- `PublicKey`: raw 32-byte X25519 key. `from_bytes`, `as_bytes`; `Display`, `FromStr` and serde use lowercase hex.
- `Seq(u64)`: position in a stream. The first event is `Seq(1)`; `Seq::ZERO` means none yet. `next()`.
- `Timestamp(i64)`: unix millis. `now()`.
- `ProtocolVersion { major, minor }`, `CURRENT = 0.18`. `is_compatible` only compares majors; `check` returns the `VersionMismatch` error the host puts in `Rejected`.

## Model

- `HostPath(String)`: a path on the host. Not a `PathBuf`, since the host may run a different OS than the client. On the host itself, `as_path()` gives it as a native `Path` and `From<&Path>` makes one.
- `DEFAULT_THREAD_TITLE` (`"New thread"`): the title the host gives a thread created without one. Clients compare against it to auto-title a thread from its first message.
- `HarnessId`: string newtype with `CLAUDE_CODE`, `CODEX`, `RAW_PTY` (`"claude_code"`, `"codex"`, `"raw_pty"`). Not an enum, so a newer host can offer harnesses an older client doesn't know.
- `HarnessInfo { id, name, available, version, models, default_model, access, status, skills }`: `skills` (left out when `false`) says it has skills to list (`ListSkills`) and take (`ContentBlock::Skill`). `models` (`ModelInfo { id, label, description, efforts, fast_mode, default_effort }`, newest and most used first; `default_effort` is the harness's own default for that model, left out when it has none) is empty for a harness without a choice. `access` is the `Access` levels it offers, most careful first (the first is the default). `.model(&config)` is the model a config runs on (its pick, else the default, else the first); `.fit(&config)` makes a config valid for the harness: a model it has, an effort that model takes (else `ModelInfo::default_effort()`: the model's own default when it takes it, else High, else Medium, else its first), fast mode only where offered, an access level it offers (else its first); the model fields unchanged without models, the access unchanged without levels. `.update_available() -> Option<&str>`: the latest version, when the CLI is installed and its version is older (dotted numbers compared part by part, anything after `-` or `+` ignored).
- `HarnessStatus` (`#[serde(default)]`, `None`s left out): the CLI behind a harness as the host last checked it. `checked` (whether it has been, by `RefreshHarnesses`), `path` (the binary, a `HostPath`), `latest_version`, `account: Option<HarnessAccount>` (`None`: no accounts, or it couldn't tell), `activity: Option<HarnessActivity>`, `error` (what last went wrong checking, signing in or out, or updating; a message for the user).
- `HarnessAccount { signed_in, email, method, plan, organization }`: labels for the user to read ("Max 5×", "Claude account"), not the CLI's raw values.
- `HarnessActivity`: `Checking`, `SigningIn { url, takes_code }` (`url` once the CLI has shown the sign-in page; `takes_code`: that page shows a code to send back with `SubmitSignInCode`), `SigningOut`, `Updating`, anything else `Unknown`.
- `Access`: how much the agent may do without asking, in Kune's terms; each harness maps the levels it offers onto its own modes. `Supervised` (asks before edits and commands), `AcceptEdits` (edits without asking), `Auto` (the harness decides what's safe, asks for the rest), `FullAccess` (never asks); `"supervised"`, `"accept_edits"`, `"auto"`, `"full_access"`, anything else `Unknown`. No plan mode.
- `Effort`: `Low`, `Medium`, `High`, `XHigh`, `Max` (`"low"` … `"xhigh"`, `"max"`, as the CLIs spell them; `as_str()`).
- `RunConfig { model, effort, fast_mode, access }` (`#[serde(default)]`): what a thread's sessions run on; unset fields leave it to the harness. `.needs_restart(&other)`: whether a session started with one has to restart to run the other (model, effort or fast mode differ); an access change applies to a live session.
- `ProjectIcon { media_type, data }`: an image file from a project's folder (favicon, logo, app icon); `data` is base64.
- `Project` (+ `repo: Option<String>`: the repository it is, the same on every device that has it: `commit:<root commit>`, else `remote:<host/owner/repo>` from `origin`; `None` outside git, left out of the JSON then), `Thread` (+ `Worktree`, `ThreadStatus`, its `config: RunConfig`, and `pinned_at: Option<Timestamp>`: when it was pinned to the top of its project, left out when `None`), `Session` (+ `EndReason`). `Session::harness_session_id` is the harness's own ID, e.g. Claude's `--resume` ID.
- `Item { id, session_id, turn_id, status, created_at, completed_at, kind }`: one timeline entry. `completed_at` is set by the host when the item completes (`None` while in progress, for items an ended session cut short, and for items stored before 0.3); it's left out of the JSON when `None`. `Item::new(session_id, turn_id, status, kind)` makes one with a fresh ID, created now. `ItemKind`: `UserMessage { content }`, `AssistantMessage { text }`, `Reasoning { text }`, `ToolCall(ToolCall)`, `Error { message }`, `Compaction(Compaction)`.
- `Compaction { trigger, tokens_before, tokens_after }` (`#[serde(default)]`): the harness summarizing the conversation to free its context. In progress while it runs, completed with `trigger` (`CompactionTrigger`: `Auto`, `Manual`) the context before, and the harness's own count after if it has one; completed again (same ID) with `tokens_after` once the next model call measures it.
- `ToolCall { name, title, tool: ToolKind, input, output }`. `ToolKind` is the UI category; unknown kinds decode to `Other`.
- `ContentBlock`: `Text`, `Image { media_type, data }` (base64), `FileRef { path }`, `Attachment(Attachment)`, `Skill { name }` (one of the harness's skills, for it to use; each harness writes it its own way).
- `Skill { name, description, scope }`: something a harness does on request, from its own files. `scope: SkillScope` is `User` (the user's own), `Project` (the project's), anything else `Unknown` (the default).
- `Attachment { kind, name, path, media_type, size }`: a file attached to a message, stored on the host by `UploadAttachment`. `path` is the host's copy, `name` the original file's. `AttachmentKind`: `Image` (the types models take as images, `AttachmentKind::IMAGE_TYPES`: PNG, JPEG, GIF, WebP; `AttachmentKind::of(media_type)`), `File`. `MAX_ATTACHMENT` (10 MiB): the most one may be, so its base64 fits a frame.
- `Approval { id, session_id, item_id, title, detail, requested_at, questions }`, `ApprovalDecision`, `TurnOutcome`. `questions` (`Question { question, header, options: Vec<QuestionOption { label, description }>, multi_select }`, left out of the JSON when empty) makes it a request for answers instead of permission: `ResolveApproval` with `Allow` carries `answers` (one per question: picked labels or the user's own words), `Deny` skips them.
- `Usage`: token counts and optional `cost_usd`, with `AddAssign` for totals.
- `FileRoot` (`Project { project_id }` or `Thread { thread_id }`: the thread's worktree, else its project's root), `FileMatches { paths, hidden, truncated, incomplete }` (paths relative and `/`-separated, a hidden flag each) and `DirEntry { name, directory, hidden }`: a host's project files, for clients on other devices.
- `ContextUsage { used_tokens, window_tokens }`: how full the conversation's context window is, as of the harness's last model call; `window_tokens` is `None` until the harness knows the model's window. `.fraction()` is 0 to 1 (`None` without a window).

## Streams

- **Host stream** (`HostEvent`): the sidebar and the providers. `ProjectAdded`/`Updated`/`Removed`, `ThreadCreated`/`Updated`/`Removed`, `HarnessUpdated(HarnessInfo)`. Updates carry the whole `Project`, `Thread` or `HarnessInfo`. No `Seq`: subscribing gets a `HostSnapshot`, then live events.
- **Thread stream** (`ThreadEvent`), one per thread and persisted with its `Seq`: `SessionStarted`/`Ended`, `TurnStarted`/`Completed`, `ItemStarted`/`Completed`, `ApprovalRequested`/`Resolved`, `ContextUpdated { session_id, context }` (the harness's report of its context window, whenever it changes; any harness can send it). The `Seq` is per thread, not per session, so one thread's history is one ordered log across harness restarts.
- **Deltas** (`ThreadDelta`): `Text { item_id, text }` and `ToolOutput { item_id, chunk }`. Ephemeral: no `Seq`, never stored. The `ItemCompleted` that follows has the full content.

## Messages

- `ClientMessage`: `Hello`, `Request { id, command }`, `Subscribe { stream, since }`, `Unsubscribe { stream }`, `Ping`.
- `HostMessage`: `Welcome`, `Rejected { error }`, `Response { id, result }`, `HostSnapshot`/`HostEvent`, `ThreadSnapshot`/`ThreadEvent`/`ThreadDelta`, `Pong`. Host and thread streams have separate variants, so a `HostEvent` can't go out on a thread stream.
- `Response.result` is `{"ok": reply}` or `{"error": {code, message}}`.
- `Stream`: `Host` or `Thread { thread_id }`.

### Handshake

1. The client sends `Hello` first.
2. The host answers `Welcome`, or `Rejected` and closes. A major version mismatch is `Rejected` with `VersionMismatch` (`ProtocolVersion::check`).

### Subscribing and replay

- Host stream: `since` is ignored. The host sends a `HostSnapshot`, then every `HostEvent` after it. A client always gets a fresh snapshot when it reconnects, and the host can send another one mid-stream (e.g. the client fell behind); each snapshot replaces everything.
- Thread streams: `since: Some(n)` makes the host replay the events after `n` if it still has them; otherwise it sends a snapshot first. `None` always gets a snapshot. Live events follow either way.
- Deltas aren't stored, so replaying events can't rebuild the text of an item still in progress. The host should send a snapshot instead of a replay when the thread has an in-progress item.
- Clients apply each thread event with `apply`; a `Gap` means they missed something and should resubscribe with `since: Some(state.seq)`.

### Commands

`CreateProject`, `RemoveProject`, `GetProjectIcon { project_id }`, `CreateThread { project_id, harness, title, worktree, config }`, `SetThreadConfig { thread_id, config }`, `RenameThread`, `ArchiveThread`, `PinThread { thread_id, pinned }`, `SendMessage`, `Interrupt`, `StopThread`, `ResolveApproval`, `ListHarnesses`, `UploadAttachment { name, data }` (base64), `GetAttachment { path }`, `GenerateText { harness, model, prompt }` (a one-off answer outside any thread; `model: None` is the harness default), `ListSkills { harness, project_id }` (the harness's skills for the project), `SearchFiles { root, query, include_hidden }`, `ListDirectory { root, path }` (`path` relative, `/`-separated, empty for the root), and for the providers: `RefreshHarnesses { harness }` (`None`: all), `SignIn { harness }`, `SubmitSignInCode { harness, code }`, `CancelSignIn { harness }`, `SignOut { harness }`, `UpdateHarness { harness }`, whose results come as `HarnessUpdated`. `Reply`: `Ok`, `Project { project }`, `Thread { thread }`, `Harnesses { harnesses }`, `ProjectIcon { icon: Option<ProjectIcon> }`, `Attachment { attachment }`, `AttachmentData { media_type, data }` (base64), `Text { text }`, `Skills { skills }`, `Files { files }`, `Directory { entries }`. A `RequestId` is the client's to reuse: sending the same request again (after a reconnect) gets the first run's reply without running it twice. Errors are `ProtocolError { code, message }` (a `thiserror` error) with `ErrorCode`: `NotFound`, `InvalidRequest`, `InvalidState`, `Unsupported`, `VersionMismatch`, `Internal`. The host answers `Command::Unknown` with `Unsupported`.

### Version history

- **0.4**: `Thread.config`, `CreateThread.config` and `HostState.harnesses` (all `#[serde(default)]`), `HarnessInfo.models` / `default_model` (`#[serde(default)]`), `Command::SetThreadConfig`.
- **0.5**: `RunConfig.access` and `HarnessInfo.access` (`#[serde(default)]`), `Access`.
- **0.6**: `Command::GetProjectIcon`, `Reply::ProjectIcon`, `ProjectIcon`. An older host answers `Unsupported`.
- **0.7**: `ContentBlock::Attachment`, `Attachment`, `AttachmentKind`, `Command::UploadAttachment` / `GetAttachment`, `Reply::Attachment` / `AttachmentData`. An older host answers `Unsupported`; an older client reads an attachment block as `Unknown`.
- **0.18**: `Project.repo` (`#[serde(default)]`, left out when `None`). An older peer ignores it; an older host's projects never merge across devices.
- **0.17**: `Command::SearchFiles` / `ListDirectory`, `Reply::Files` / `Directory`, `FileRoot`, `FileMatches`, `DirEntry`. An older host answers `Unsupported`.
- **0.16**: `Thread.pinned_at` (`#[serde(default)]`, left out when `None`), `Command::PinThread`. An older host answers `Unsupported`; an older client ignores the field.
- **0.15**: `ModelInfo.default_effort` (`#[serde(default)]`, left out when `None`). An older peer ignores it and falls back to High, else Medium.
- **0.14**: `HarnessInfo.skills` (`#[serde(default)]`), `ContentBlock::Skill`, `Skill`, `SkillScope`, `Command::ListSkills`, `Reply::Skills`. An older host answers `Unsupported` and drops a skill block (`Unknown`); an older client reads one as `Unknown`.
- **0.13** adds `ThreadState.interrupted_turns`. Older snapshots default to an empty set.
- **0.12**: `ItemKind::Compaction`, `Compaction`, `CompactionTrigger`. An older client reads the item as `Unknown`.
- **0.11**: `HarnessInfo.status` (`#[serde(default)]`), `HarnessStatus`, `HarnessAccount`, `HarnessActivity`, `HostEvent::HarnessUpdated`, `Command::RefreshHarnesses` / `SignIn` / `SubmitSignInCode` / `CancelSignIn` / `SignOut` / `UpdateHarness`. An older host answers `Unsupported`; an older client reads the event as `Unknown`.
- **0.10**: `ThreadEvent::ContextUpdated`, `ContextUsage`, `ThreadState.context` (`#[serde(default)]`). An older peer reads the event as `Unknown`.
- **0.9**: `Approval.questions`, `Question`, `QuestionOption`, `ResolveApproval.answers` (both `#[serde(default)]`, left out when empty), `ToolKind::Question` (an older peer reads it as `Other`).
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

`HostState { projects, threads, harnesses }` and `ThreadState { thread_id, seq, sessions, items, pending_approvals, active_turn, usage, context }` are both the client's model and the snapshots the host sends. The host and clients run the same code:

- `HostState::apply(&event)`: applies the event as it is. `harnesses` comes with a snapshot; `HarnessUpdated` replaces one by ID (or adds it at the end).
- `ThreadState::apply(seq, &event) -> Result<(), Gap>`: `seq <= self.seq` is a duplicate and is ignored; `self.seq + 1` is applied; anything else returns `Gap { expected, got }` and leaves the state alone.
- `ThreadState::new(thread_id)`, `ThreadState::apply_delta(&delta) -> bool`: appends to the matching item if it's in progress and of the right kind (text to an assistant message or reasoning item, chunks to a tool call's `output`). Deltas for unknown or finished items are dropped.
- Rules:
  - `ItemStarted`/`ItemCompleted` replace the item with the same ID, or append it. Same for sessions, approvals, projects and threads.
  - `SessionEnded` sets the session's `ended_at` and `end_reason`, marks its in-progress items `Interrupted`, drops its pending approvals, and clears `active_turn` if it belonged to that session.
  - `TurnCompleted` adds its usage to `usage`, records the turn ID in `interrupted_turns` for an interrupted outcome, and clears `active_turn` if it's the same turn.
  - `ApprovalResolved` removes the approval from `pending_approvals`.
  - `ContextUpdated` replaces `context`, keeping the last known `window_tokens` when the event has none (a harness process that hasn't learned the window yet).
  - `ProjectRemoved` also removes the project's threads.
  - Lookups search from the end, since recent entries are the ones that change.

## Codec

`encode(&T) -> Result<Vec<u8>, CodecError>` and `decode(&[u8]) -> Result<T, CodecError>`. JSON for now; callers only use these two, so the format can change. Both fail with `CodecError::TooLarge` above `MAX_FRAME` (16 MiB). Framing belongs to each transport.

## Relay format

The relay (`server/src/relay.ts`) only reads the binary header; the payload is Noise ciphertext. The [`relay`](relay.md) crate builds on it.

```text
version: u8 | kind: u8 | to: [u8; 16] | from: [u8; 16] | channel: u32 (big-endian) | payload…
```

- `RELAY_VERSION = 1`, `HEADER_LEN = 38`. `to` and `from` are the `DeviceId` UUID bytes.
- `channel`: the low 31 bits are the channel ID the client picked (`MAX_CHANNEL`); the top bit is set when the host sent the frame. `RelayFrame { kind, to, from, channel, sender: Sender::{Client, Host}, payload }`. Two devices can each be the other's host at once, so the ID alone doesn't say which channel a frame is on.
- `FrameKind`: `Handshake = 1`, `Chunk = 2`, `Final = 3`, `Close = 4`.
- `RelayFrame::encode()`/`decode()`, failing with `RelayError` (`TooShort`, `UnsupportedVersion`, `UnknownKind`, `PayloadTooLarge` above `NOISE_MAX_MESSAGE`).
- `NOISE_PATTERN = "Noise_IK_25519_ChaChaPoly_BLAKE2s"`, using the static keys from [`identity`](identity.md). `NOISE_MAX_MESSAGE = 65535`, `NOISE_MAX_PLAINTEXT = 65519`.
- A Noise message is at most 64 KiB, so `split_message(&bytes)` splits an encoded message into `Chunk` pieces ending with a `Final`; each piece is encrypted into one frame. The receiver decrypts and concatenates until `Final`.
- The relay must check that `from` is the device that logged in on that connection.

`tests/noise.rs` runs an IK handshake between two `identity`-style keys and sends a small and a 200 KB `ClientMessage` through encrypt → split → frame → unframe → decrypt → decode.

## Dependencies

`serde`, `serde_json`, `uuid` (`v7`, `serde`), `thiserror`, `hex`. Dev: `snow`, `x25519-dalek`.
