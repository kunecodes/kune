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
| `relay` | Relay frames, Noise constants and prologue, pairing codes, channel gate and relay control messages |

The common types are re-exported at the crate root.

## IDs and basics

- `DeviceId`, `ProjectId`, `ThreadId`, `SessionId`, `TurnId`, `ItemId`, `ApprovalId`, `RequestId`: UUIDv7 newtypes made by `define_id!`. `generate()`, `const from_uuid()` (for loading from SQLite and for tests), `as_uuid()`. Serialized as the hyphenated UUID string; `Debug` is `ThreadId(…)`.
- `PublicKey`: raw 32-byte X25519 key. `from_bytes`, `as_bytes`; `Display`, `FromStr` and serde use lowercase hex.
- `Seq(u64)`: position in a stream. The first event is `Seq(1)`; `Seq::ZERO` means none yet. `next()`.
- `Timestamp(i64)`: unix millis. `now()`.
- `ProtocolVersion { major, minor }`, `CURRENT = 0.28`. `is_compatible` only compares majors; `check` returns the `VersionMismatch` error the host puts in `Rejected`.

## Model

- `HostPath(String)`: a path on the host. Not a `PathBuf`, since the host may run a different OS than the client. On the host itself, `as_path()` gives it as a native `Path` and `From<&Path>` makes one.
- `DEFAULT_THREAD_TITLE` (`"New thread"`): the title the host gives a thread created without one. Clients compare against it to auto-title a thread from its first message.
- `HarnessId`: string newtype with `CLAUDE_CODE`, `CODEX`, `RAW_PTY` (`"claude_code"`, `"codex"`, `"raw_pty"`). Not an enum, so a newer host can offer harnesses an older client doesn't know.
- `HarnessInfo { id, name, available, version, models, default_model, access, status, skills }`: `skills` (left out when `false`) says it has skills to list (`ListSkills`) and take (`ContentBlock::Skill`). `models` (`ModelInfo { id, label, description, efforts, fast_mode, default_effort }`, newest and most used first; `default_effort` is the harness's own default for that model, left out when it has none) is empty for a harness without a choice. `access` is the `Access` levels it offers, most careful first (the first is the default). `.model(&config)` is the model a config runs on (its pick, else the default, else the first); `.fit(&config)` makes a config valid for the harness: a model it has, an effort that model takes (else `ModelInfo::default_effort()`: the model's own default when it takes it, else High, else Medium, else its first), fast mode only where offered, an access level it offers (else its first); the model fields unchanged without models, the access unchanged without levels. `.update_available() -> Option<&str>`: the latest version, when the CLI is installed and its version is older (dotted numbers compared part by part, anything after `-` or `+` ignored).
- `HarnessStatus` (`#[serde(default)]`, `None`s left out): the CLI behind a harness as the host last checked it. `checked` (whether it has been, by `RefreshHarnesses`), `path` (the binary, a `HostPath`), `latest_version`, `account: Option<HarnessAccount>` (`None`: no accounts, or it couldn't tell), `activity: Option<HarnessActivity>`, `error` (what last went wrong checking, signing in or out, or updating; a message for the user).
- `HarnessAccount { signed_in, email, method, plan, organization }`: labels for the user to read ("Max 5×", "Claude account"), not the CLI's raw values.
- `HarnessActivity`: `Checking`, `SigningIn { url, takes_code }` (`url` once the CLI has shown the sign-in page; `takes_code`: that page shows a code to send back with `SubmitSignInCode`), `SigningOut`, `Updating`, anything else `Unknown`.
- `Access`: how much the agent may do without asking, in Kune's terms; each harness maps the levels it offers onto its own modes. `Supervised` (asks before edits and commands), `AcceptEdits` (edits without asking), `Auto` (the harness decides what's safe, asks for the rest), `FullAccess` (never asks); `"supervised"`, `"accept_edits"`, `"auto"`, `"full_access"`, anything else `Unknown`. No plan mode.
- `Effort`: `Low`, `Medium`, `High`, `XHigh`, `Max` (`"low"` … `"xhigh"`, `"max"`, as the CLIs spell them; `as_str()`, `parse()`).
- `RunConfig { model, effort, fast_mode, access }` (`#[serde(default)]`): what a thread's sessions run on; unset fields leave it to the harness. `.needs_restart(&other)`: whether a session started with one has to restart to run the other (model, effort or fast mode differ); an access change applies to a live session.
- `ProjectIcon { media_type, data }`: an image file from a project's folder (favicon, logo, app icon); `data` is base64.
- `Project`, `Thread` (+ `Worktree`, `ThreadStatus`, its `config: RunConfig`, `pinned_at: Option<Timestamp>`: when it was pinned to the top of its project, and `parent: Option<ThreadId>`: the thread whose agent started it with Kune's `start_thread` tool; both left out when `None`), `Session` (+ `EndReason`). `Session::harness_session_id` is the harness's own ID, e.g. Claude's `--resume` ID.
- `Item { id, session_id, turn_id, status, created_at, completed_at, kind }`: one timeline entry. `completed_at` is set by the host when the item completes (`None` while in progress, for items an ended session cut short, and for items stored before 0.3); it's left out of the JSON when `None`. `Item::new(session_id, turn_id, status, kind)` makes one with a fresh ID, created now. `ItemKind`: `UserMessage { content }`, `AssistantMessage { text }`, `Reasoning { text }`, `ToolCall(ToolCall)`, `Error { message }`, `Compaction(Compaction)`.
- `Subagent { call, session_id, turn_id, status, started_at, completed_at }`: an agent the thread's agent started with a tool call. `call` is that call's `ItemId` and names the subagent; `turn_id` is the turn of its own items, never one of the thread's, and a subagent sent more work starts another. `Subagent::new(call, session_id, turn_id)`, `.finished(status)`, `.is_running()`.
- `Compaction { trigger, tokens_before, tokens_after }` (`#[serde(default)]`): the harness summarizing the conversation to free its context. In progress while it runs, completed with `trigger` (`CompactionTrigger`: `Auto`, `Manual`) the context before, and the harness's own count after if it has one; completed again (same ID) with `tokens_after` once the next model call measures it.
- `ToolCall { name, title, tool: ToolKind, input, output }`. `ToolKind` is the UI category; unknown kinds decode to `Other`.
- `ContentBlock`: `Text`, `Image { media_type, data }` (base64), `FileRef { path }`, `Attachment(Attachment)`, `Skill { name }` (one of the harness's skills, for it to use; each harness writes it its own way).
- `Skill { name, description, scope }`: something a harness does on request, from its own files. `scope: SkillScope` is `User` (the user's own), `Project` (the project's), anything else `Unknown` (the default).
- `Attachment { kind, name, path, media_type, size }`: a file attached to a message, stored on the host by `UploadAttachment`. `path` is the host's copy, `name` the original file's. `AttachmentKind`: `Image` (the types models take as images, `AttachmentKind::IMAGE_TYPES`: PNG, JPEG, GIF, WebP; `AttachmentKind::of(media_type)`), `File`. `MAX_ATTACHMENT` (10 MiB): the most one may be, so its base64 fits a frame.
- `Approval { id, session_id, item_id, title, detail, requested_at, questions, secret }`, `ApprovalDecision`, `TurnOutcome`. `questions` (`Question { question, header, options: Vec<QuestionOption { label, description }>, multi_select }`, left out of the JSON when empty) makes it a request for answers instead of permission: `ResolveApproval` with `Allow` carries `answers` (one per question: picked labels or the user's own words), `Deny` skips them.
- `SecretRequest { placeholder }`: an approval's `secret` (left out of the JSON when `None`) makes it a request for a key, token or password: `title` says which, `detail` why. `ProvideSecret` gives the value, `ResolveApproval` can only decline.
- `Secret(String)`: that value. Its `Debug` leaves it out, so a logged command can't leak it.
- `Usage`: token counts and optional `cost_usd`, with `AddAssign` for totals.
- `ContextUsage { used_tokens, window_tokens }`: how full the conversation's context window is, as of the harness's last model call; `window_tokens` is `None` until the harness knows the model's window. `.fraction()` is 0 to 1 (`None` without a window).

## Streams

- **Host stream** (`HostEvent`): the sidebar and the providers. `ProjectAdded`/`Updated`/`Removed`, `ThreadCreated`/`Updated`/`Removed`, `HarnessUpdated(HarnessInfo)`. Updates carry the whole `Project`, `Thread` or `HarnessInfo`. No `Seq`: subscribing gets a `HostSnapshot`, then live events.
- **Thread stream** (`ThreadEvent`), one per thread and persisted with its `Seq`: `SessionStarted`/`Ended`, `TurnStarted`/`Completed`, `TurnWithdrawn { turn_id }` (the user took its message back before the agent answered; comes before the turn's `TurnCompleted`), `ItemStarted`/`Completed`, `ApprovalRequested`/`Resolved`, `ContextUpdated { session_id, context }` (the harness's report of its context window, whenever it changes; any harness can send it), `PromptSuggested { turn_id, text }` (the agent's guess at the user's next message, after the turn it follows), `SubagentUpdated(Subagent)` (one started, finished or started again) and `SubagentItem { call, item }` (an item of that subagent, whole, whenever it changes). The `Seq` is per thread, not per session, so one thread's history is one ordered log across harness restarts.
- **Deltas** (`ThreadDelta`): `Text { item_id, text }` and `ToolOutput { item_id, chunk }`. Ephemeral: no `Seq`, never stored. The `ItemCompleted` that follows has the full content. Hosts merge consecutive deltas for one item (`ThreadDelta::merge`) before sending them, so a client may get fewer, larger deltas than the harness produced.

## Messages

- `ClientMessage`: `Hello`, `Request { id, command }`, `Subscribe { stream, since }`, `Unsubscribe { stream }`, `Ping`.
- `HostMessage`: `Welcome`, `Rejected { error }`, `Response { id, result }`, `HostSnapshot`/`HostEvent`, `ThreadSnapshot`/`ThreadEvent`/`ThreadDelta`, `FilesChanged { root, paths, rescan }`, `GitHead { root, head }`, `Pong`. Host and thread streams have separate variants, so a `HostEvent` can't go out on a thread stream.
- `Response.result` is `{"ok": reply}` or `{"error": {code, message}}`.
- `Stream`: `Host`, `Thread { thread_id }` or `Files { root }`.

### Handshake

1. The client sends `Hello` first.
2. The host answers `Welcome`, or `Rejected` and closes. A major version mismatch is `Rejected` with `VersionMismatch` (`ProtocolVersion::check`).

### Subscribing and replay

- Host stream: `since` is ignored. The host sends a `HostSnapshot`, then every `HostEvent` after it. A client always gets a fresh snapshot when it reconnects, and the host can send another one mid-stream (e.g. the client fell behind); each snapshot replaces everything.
- Thread streams: `since: Some(n)` makes the host replay the events after `n` if it still has them; otherwise it sends a snapshot first. `None` always gets a snapshot. Live events follow either way.
- Deltas aren't stored, so replaying events can't rebuild the text of an item still in progress. The host should send a snapshot instead of a replay when the thread has an in-progress item.
- Clients apply each thread event with `apply`; a `Gap` means they missed something and should resubscribe with `since: Some(state.seq)`.
- Files streams: nothing comes first; `FilesChanged` follows whenever entries under the root change (`paths` relative to it, deduplicated, batched for 100 ms). `rescan` means the host lost track and anything shown may be stale. Changes while disconnected are lost, so a client should re-read what it shows after resubscribing.
- Git streams (`Stream::Git { root }`): `GitHead` with the root's head at once, then again whenever it changes, whoever switched it. `head: None` is a folder that isn't in a Git repository.

### Commands

`CreateProject`, `RemoveProject`, `GetProjectIcon { project_id }`, `CreateThread { project_id, harness, title, worktree, config, thread_id }`, `SetThreadConfig { thread_id, config }`, `RenameThread`, `ArchiveThread`, `PinThread { thread_id, pinned }`, `PrepareSession { thread_id, new: Option<NewSession>, suggest }` (a message is being written: the host may start the agent now; `NewSession { project_id, harness, config }` for a thread that doesn't exist yet, whose `CreateThread` then uses the same `thread_id`), `SendMessage { thread_id, content, message_id, steer, suggest }` (`suggest`: have the agent guess the user's next message once the turn is done, `PromptSuggested`, if its harness can; `PrepareSession`'s is what the message to come will say; `steer`: while a turn runs, the message goes into it, for the agent to read after its next tool call, instead of being refused; with no turn it's an ordinary message), `Interrupt { thread_id, take_back }` (`take_back`: if the agent hasn't answered by the time it stops, the turn is withdrawn, its message with it), `StopThread`, `ResolveApproval`, `ListHarnesses`, `UploadAttachment { name, data }` (base64), `GetAttachment { path }`, `GenerateText { harness, model, prompt }` (a one-off answer outside any thread; `model: None` is the harness default), `ListSkills { harness, project_id }` (the harness's skills for the project), `BrowseFolders { path }` (the folders in a folder on the host, its home without one; for picking a project's folder from another device), the file commands on a `FileRoot` (`ListDirectory { root, path }`: a folder's entries; `SearchFiles { root, query, show_hidden }`: files whose relative path has every word of `query`, best first, up to 500; `CreateEntry { root, path, directory }`, `RenameEntry { root, path, name }`, `TrashEntry { root, path }`; see below), `GetImage { root, link }` (an image file inside the root, as an agent's markdown links to it: a path, relative or absolute, or a `file://` URL), the branch commands on a `FileRoot` (`ListBranches { root }`; `SwitchBranch { root, name, remote }`: `remote` for a remote's branch, `origin/topic`, which gets a local one tracking it; `CreateBranch { root, name }`: from the head, and switched to), and for the providers: `RefreshHarnesses { harness }` (`None`: all), `SignIn { harness }`, `SubmitSignInCode { harness, code }`, `CancelSignIn { harness }`, `SignOut { harness }`, `UpdateHarness { harness }`, whose results come as `HarnessUpdated`. `Reply`: `Ok`, `Project { project }`, `Thread { thread }`, `Harnesses { harnesses }`, `ProjectIcon { icon: Option<ProjectIcon> }`, `Attachment { attachment }`, `AttachmentData { media_type, data }` (base64), `Image { media_type, data, width, height }` (base64, and its own size in pixels), `Text { text }`, `Skills { skills }`, `Folders { path, parent, folders, roots }` (`parent: None` at the top of the file system; names sorted case-insensitively, hidden ones left out; `roots`: where the file system starts, the drives on Windows and `/` elsewhere), `Entries { entries: Vec<DirEntry> }` (`DirEntry { name, directory, hidden }`; `.git` left out, folders first, then by name ignoring case), `FileMatches { matches: Vec<FileMatch>, truncated, incomplete }` (`FileMatch { path, hidden }`; `truncated`: there were more, `incomplete`: some folders couldn't be read), `Branches { head: Option<GitHead>, branches: Vec<GitBranch> }` (`GitHead { branch, commit }`, `None` outside a repository; `GitBranch { name, remote, updated_at, elsewhere }`, local ones first, each last committed to first; `elsewhere`: checked out in another work tree). Errors are `ProtocolError { code, message }` (a `thiserror` error) with `ErrorCode`: `NotFound`, `InvalidRequest`, `InvalidState`, `Unsupported`, `VersionMismatch`, `Forbidden` (the caller may not do this: another device signing a harness in), `Internal`; codes from a newer version read as `Unknown`. The host answers `Command::Unknown` with `Unsupported`.

`FileRoot { project_id, thread_id }` names where the file commands and the files stream work: the project's folder, or with `thread_id` that thread's worktree (its project's folder when it has none). Paths in them are relative to it with `/` between names, `""` being the root itself, so a client never handles the host's own paths; the host joins them natively.

Client-chosen IDs (`CreateThread.thread_id`, `SendMessage.message_id`, both optional and left out when `None`) let a client retry a request whose outcome it doesn't know (the connection dropped before the reply) without creating a second thread or sending the message twice: the thread gets that ID, the user message item gets that ID, and a host that already has it treats the retry as done. Clients never retry on their own.

### Version history

- **0.28**: `Interrupt.take_back` (`#[serde(default)]`, left out when `false`), `ThreadEvent::TurnWithdrawn`. An older host ignores the flag and just interrupts; an older client reads the event as `Unknown` and keeps showing the message until its next snapshot.
- **0.27**: `ThreadEvent::SubagentUpdated` / `SubagentItem`, `Subagent`, `SubagentState`, `ThreadState.subagents` (`#[serde(default)]`, left out when empty). An older client reads the events as `Unknown` and shows only the call; an older host sends none.
- **0.26**: `ListBranches`, `SwitchBranch`, `CreateBranch`, `Reply::Branches`, `Stream::Git`, `HostMessage::GitHead`. An older host answers the commands `Unsupported` and ignores the subscription, so no branch shows.
- **0.25**: `Command::GetImage`, `Reply::Image`. An older host answers `Unsupported`, and the image's alt text shows instead.
- **0.24**: `Command::ProvideSecret`, `Secret`, `SecretRequest`, `Approval.secret` (`#[serde(default)]`, left out when `None`). An older client shows an ordinary approval, which it can only deny.
- **0.23**: `SendMessage.suggest`, `PrepareSession.suggest` (`#[serde(default)]`, left out when `false`), `ThreadEvent::PromptSuggested`, `Suggestion`, `ThreadState.suggestion`. An older host ignores the flag and suggests nothing; an older client reads the event as `Unknown`.
- **0.22**: `PrepareSession`. An older host answers `Unsupported`, and the message starts the agent.
- **0.21**: `Thread.parent` (`#[serde(default)]`, left out when `None`). An older client ignores it.
- **0.20**: `SendMessage.steer` (`#[serde(default)]`, left out when `false`). An older host ignores it and refuses the message while a turn runs.
- **0.19**: the file commands (`ListDirectory`, `SearchFiles`, `CreateEntry`, `RenameEntry`, `TrashEntry`) with `Reply::Entries` and `Reply::FileMatches`, `FileRoot`, `DirEntry`, `FileMatch`, `Stream::Files` and `HostMessage::FilesChanged`. An older host answers the commands `Unsupported` and ignores the subscription.
- **0.18**: `Command::BrowseFolders`, `Reply::Folders`. An older host answers `Unsupported`.
- **0.17**: `CreateThread.thread_id`, `SendMessage.message_id` (`#[serde(default)]`, left out when `None`). An older host ignores them. `ErrorCode::Forbidden`.
- **0.4**: `Thread.config`, `CreateThread.config` and `HostState.harnesses` (all `#[serde(default)]`), `HarnessInfo.models` / `default_model` (`#[serde(default)]`), `Command::SetThreadConfig`.
- **0.5**: `RunConfig.access` and `HarnessInfo.access` (`#[serde(default)]`), `Access`.
- **0.6**: `Command::GetProjectIcon`, `Reply::ProjectIcon`, `ProjectIcon`. An older host answers `Unsupported`.
- **0.7**: `ContentBlock::Attachment`, `Attachment`, `AttachmentKind`, `Command::UploadAttachment` / `GetAttachment`, `Reply::Attachment` / `AttachmentData`. An older host answers `Unsupported`; an older client reads an attachment block as `Unknown`.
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

`HostState { projects, threads, harnesses }` and `ThreadState { thread_id, seq, sessions, items, pending_approvals, active_turn, usage, context, suggestion, subagents }` are both the client's model and the snapshots the host sends. The host and clients run the same code:

- `HostState::apply(&event)`: applies the event as it is. `harnesses` comes with a snapshot; `HarnessUpdated` replaces one by ID (or adds it at the end).
- `ThreadState::apply(seq, &event) -> Result<(), Gap>`: `seq <= self.seq` is a duplicate and is ignored; `self.seq + 1` is applied; anything else returns `Gap { expected, got }` and leaves the state alone.
- `ThreadState::new(thread_id)`, `ThreadState::apply_delta(&delta) -> bool`: appends to the matching item if it's in progress and of the right kind (text to an assistant message or reasoning item, chunks to a tool call's `output`), the thread's or a subagent's. Deltas for unknown or finished items are dropped.
- `ThreadState::subagent(call)`; `all_items()`: the thread's items, then every subagent's.
- Rules:
  - `ItemStarted`/`ItemCompleted` replace the item with the same ID, or append it. Same for sessions, approvals, projects and threads.
  - `SubagentUpdated` adds or replaces the `SubagentState { subagent, items }` of its call. `SubagentItem` upserts into that one's `items`, never the thread's; one for an unknown subagent is dropped.
  - `SessionEnded` sets the session's `ended_at` and `end_reason`, marks its in-progress items and running subagents `Interrupted`, drops its pending approvals, and clears `active_turn` if it belonged to that session.
  - `TurnCompleted` adds its usage to `usage`, records the turn ID in `interrupted_turns` for an interrupted outcome, and clears `active_turn` if it's the same turn.
  - `TurnWithdrawn` drops the turn's items. `ThreadState::unanswered(turn_id)` says whether a turn can still be withdrawn: it gives the turn's message while it's the thread's last turn, has only that one message, and the agent has shown nothing (blank text and reasoning don't count).
  - `ApprovalResolved` removes the approval from `pending_approvals`.
  - `ContextUpdated` replaces `context`, keeping the last known `window_tokens` when the event has none (a harness process that hasn't learned the window yet).
  - `PromptSuggested` sets `suggestion` (`Suggestion { turn_id, text }`) unless a turn runs: by then it's too late. `TurnStarted` clears it; a session ending doesn't.
  - `ProjectRemoved` also removes the project's threads.
  - Lookups search from the end, since recent entries are the ones that change.

## Codec

`encode(&T) -> Result<Vec<u8>, CodecError>` and `decode(&[u8]) -> Result<T, CodecError>`. JSON for now; callers only use these two, so the format can change. Both fail with `CodecError::TooLarge` above `MAX_FRAME` (16 MiB). Framing belongs to each transport.

## Relay

`relay`: what devices and the relay say to each other. Nothing uses it yet. Each device keeps one WebSocket to the relay (subprotocol `RELAY_SUBPROTOCOL = "kune-relay.2"`): binary messages are `RelayFrame`s, text messages are JSON `RelayControl`s from the relay.

### Frames

The relay only reads the header; the payload is Noise ciphertext.

```text
version: u8 = 2 | kind: u8 | flags: u8 | reserved: u8 = 0 | peer: [u8; 16] | channel: u64 BE | payload…
```

- `RELAY_VERSION = 2`, `HEADER_LEN = 28`, `MAX_RELAY_FRAME = HEADER_LEN + NOISE_MAX_MESSAGE`.
- `RelayFrame { kind, initiator, peer, channel, payload }`. The sender sets `peer` to the destination; the relay replaces it with the authenticated sender before delivering, so a received frame's `peer` is always who sent it and a sender can't claim to be someone else.
- `initiator` (flags bit 0): whether the sender opened the channel. A channel is `(peer, channel, initiator)` at each end, so A's channel 7 to B and B's channel 7 to A are different, and both directions work at once.
- `ChannelId(u64)`: random per connection attempt, picked by the initiator. Frames for a channel the receiver doesn't have are dropped (except a `Handshake` opening one), so frames from before a reconnect do nothing. In JSON it's 16 lowercase hex digits, since a u64 doesn't survive JavaScript numbers.
- `FrameKind`: `Handshake = 1`, `Chunk = 2`, `Final = 3`, `Abort = 4` (an unauthenticated hint to drop the channel; the relay could drop it anyway).
- `RelayFrame::encode()`/`decode()`, failing with `RelayError`: `TooShort`, `UnsupportedVersion`, `UnknownKind`, `ReservedBits` (any flag but bit 0, or a non-zero reserved byte), `PayloadTooLarge` above `NOISE_MAX_MESSAGE`.
- A Noise message is at most 64 KiB, so `split_message(&bytes)` splits an encoded message into `Chunk` pieces ending with a `Final`; each piece is encrypted into one frame. The receiver decrypts and concatenates until `Final`. Each piece is its own Noise message with the next nonce, so a reordered, replayed or dropped frame fails to decrypt.

### Noise

- `NOISE_PATTERN = "Noise_IK_25519_ChaChaPoly_BLAKE2s"`, using the static keys from [`identity`](identity.md). `NOISE_MAX_MESSAGE = 65535`, `NOISE_MAX_PLAINTEXT = 65519`. The controller is the initiator and needs the host's static key.
- `prologue(account, initiator, responder, channel)`: `"kune-relay/2"`, the account's user ID, both device IDs and the channel. Both sides set it, so a handshake the relay routes to another account, device or channel fails.
- IK's first message can be replayed, so a host must not admit a channel before the initiator's first transport message decrypts.
- `PairingCode::from_handshake_hash(hash)`: six digits from `SHA-256("kune-sas/1" ‖ handshake hash)`, shown as `482 913` (`Display`). Both ends of one handshake get the same code; someone in the middle runs two handshakes and the codes differ.

### Gate

The first encrypted messages on a channel, before `ClientMessage`/`HostMessage`:

- `GateRequest` (controller → host): `Open { name, platform, app_version, protocol }`, then `PairingRequest` if the host asks for pairing.
- `GateReply` (host → controller): `Admitted`, `PairingRequired`, `Paired`, `Denied { reason }`. After `Admitted` or `Paired` the channel carries the normal protocol, starting with `Hello`.
- `DenyReason`: `Revoked`, `IncomingDisabled`, `IdentityChanged`, `RateLimited`, `Incompatible`, `Declined`, `Expired`.

### Control

`RelayControl` (relay → device, JSON text):

- `Ready { device_id, epoch, devices, revoked_keys }`: always first; nothing is routed to a socket before it, so a host applies `revoked_keys` before anyone can reach it.
- `Presence { device_id, online, epoch, accepts_remote }`: a new `epoch` means the device has a new socket, so every channel with it is gone.
- `DeviceUpdated(DirectoryDevice)`, `DeviceRevoked(RevokedKey)`.
- `Undeliverable { peer, channel, reason }` (`UndeliverableReason`: `Offline`, `UnknownDevice`, `Busy`), `ChannelReset { peer, channel }` (the relay dropped frames under backpressure), `GoingAway { retry_after_ms }`.
- `DirectoryDevice { id, name, platform, version, public_key, created_at, last_seen_at, accepts_remote, online }`, `RevokedKey { device_id, public_key, revoked_at }` (trust a host gave the key after `revoked_at`, a re-pairing, still stands).
- `close`: the relay's WebSocket close codes: `SIGNED_OUT` 4401, `DEVICE_REMOVED` 4403, `HEARTBEAT_TIMEOUT` 4408, `SUPERSEDED` 4409, `FRAME_REJECTED` 4413, `RATE_LIMITED` 4429, `SERVER_RESTART` 4500.

Every enum here has an `Unknown` variant like the rest of the protocol.

### Tests

`tests/noise.rs` runs IK handshakes between `identity`-style keys through a simulated relay that stamps the sender: a small and a 200 KB `ClientMessage` through encrypt → split → frame → unframe → decrypt → decode; reordered and replayed frames failing; both ends getting the same pairing code, and a swapped directory key giving different ones; a handshake routed to another channel, account or device failing; a replayed first message giving no working session. `tests/wire.rs` pins the gate and control JSON.

## Dependencies

`serde`, `serde_json`, `uuid` (`v7`, `serde`), `thiserror`, `hex`, `sha2` (pairing codes). Dev: `snow`, `x25519-dalek`.
