# protocol

The wire types shared by hosts, clients and the relay, and the reducer that turns events into state. Pure data: no I/O, async or GPUI.

## Map

`src/lib.rs` re-exports everything at the root, except the relay's types, which stay in `protocol::relay`.

| File | Holds |
| --- | --- |
| `message.rs` | The envelopes: `ClientMessage`, `HostMessage`, `Stream` |
| `command.rs` | `Command` (what a client asks) and `Reply` |
| `event.rs` | `HostEvent`, `ThreadEvent`, `ThreadDelta` |
| `model.rs` | The records the others carry, listed below |
| `state.rs` | The reducer: `HostState`, `ThreadState`, `SubagentState`, `Gap` |
| `ids.rs` | UUID IDs (`define_id!`), `PublicKey`, `Seq`, `Timestamp` |
| `version.rs` | `ProtocolVersion::CURRENT`, `is_compatible`, `check` |
| `codec.rs` | `encode`, `decode`, `MAX_FRAME`. JSON; framing is the transport's job |
| `error.rs` | `ProtocolError`, `ErrorCode` |
| `terminal.rs` | `TerminalSize`, `TerminalData` (base64 in JSON) |
| `relay.rs` | Frames, control messages, pairing and close codes, see [Relay](#relay) |

`model.rs` by topic:

- Files and git: `HostPath`, `FileRoot`, `DirEntry`, `FileMatch`, `GitHead`, `GitBranch`, `GitChange`, `GitStatus`
- History: `GitRepository` with its `GitUpstream`, `GitCommit`, `GitRef`, `GitCommitFile`, `GitLines`, `GitTips` (where a list of commits starts), `ChangesScope` (what changed files are compared with)
- Harnesses: `HarnessId`, `HarnessInfo`, `HarnessStatus`, `HarnessAccount`, `HarnessActivity`, `HarnessUsage` with its `UsageLimit`s and `UsageForecast`, `ModelInfo`, `Effort`, `Access`, `RunConfig`, `Skill`, `SkillScope`
- Projects and threads: `Project`, `ProjectIcon`, `RecentFolder`, `Thread`, `ThreadStatus`, `Hidden`, `ForkedFrom`, `Worktree`, `WorktreeOptions`, `WorktreeBase`, `NewSession`
- Timeline: `Session`, `EndReason`, `Item`, `ItemStatus`, `ItemKind`, `ToolCall`, `ToolKind`, `Compaction`, `Handoff`, `HandoffReason`, `BackgroundTask`, `BackgroundEnded`, `Goal`, `GoalCheck`, `GoalVerdict`, `Subagent`
- Message content: `ContentBlock`, `Attachment`, `AttachmentKind`, `LineRange`, `file_mention` (a file as it's shown and as most agents take it)
- Approvals: `Approval`, `ApprovalDecision`, `Question`, `QuestionOption`, `ActionRequest`, `ActionDetail`, `SecretRequest`, `Secret`
- Projects' secrets: `Project::secrets`, `ContentBlock::Secret`, `secret_name`, which turns what was typed into the name it's saved as
- Usage: `TurnOutcome`, `Usage`, `ContextUsage`

### Commands

Each gets one `Reply`; the ones without a type below get `Reply::Ok`.

| Group | Commands |
| --- | --- |
| Projects | `CreateProject` → `Project`, `RemoveProject` (deletes its threads), `HideProject` (keeps them), `RenameProject` and `SetProjectIcon` → `Project`, `GetProjectIcon` → `ProjectIcon`, `SaveSecret` and `RemoveSecret` → `Project` |
| Threads, all → `Thread` | `CreateThread`, `ForkThread` (a thread that continues another), `SetThreadConfig`, `SetThreadHarness`, `RenameThread`, `ArchiveThread`, `PinThread`, `MarkThread`, `MuteThread`, `HideThread`, `RenameWorktreeBranch` |
| Running | `PrepareSession`, `SendMessage`, `Interrupt`, `WithdrawMessage` (a steered message the agent hasn't read), `StopThread`, `StopBackground`, `ClearGoal`, `ResolveApproval`, `ProvideSecret`, `ProvideSavedSecret` |
| Harnesses | `ListHarnesses` → `Harnesses`, `ListSkills` → `Skills`, `GenerateText` → `Text`. `RefreshHarnesses`, `SignIn`, `SubmitSignInCode`, `CancelSignIn`, `SignOut`, `UpdateHarness`: what comes of them arrives as `HostEvent::HarnessUpdated` |
| Attachments | `UploadAttachment` → `Attachment`, `GetAttachment` → `AttachmentData`, `GetImage` → `Image` |
| Files | `BrowseFolders` → `Folders` (any folder on the host), `ListRecentFolders` → `RecentFolders` (where the agents were used), `ListDirectory` → `Entries`, `ReadFile` → `File` (text up to `MAX_FILE_TEXT`), `WriteFile` → `Written` (only over the `version` it was read with), `ReadCommitted` → `Committed` (the same file in the last commit), `ListChanges` → `Changes` (the files that differ from it), `SearchFiles` → `FileMatches`, `FindFiles` → `FilesFound` (the files that paths in a text mean, one answer per path), `CreateEntry`, `RenameEntry`, `TrashEntry` |
| Branches | `ListBranches` → `Branches`, `SwitchBranch`, `CreateBranch` |
| History | `GetRepository` → `Repository` (`None` for a folder that's in none), `ListCommits` → `Commits` (a page of them, or what a `query` finds), `GetCommit` → `Commit` (its message and files), `ReadCommitFile` → `CommitFile` (a file before and after it) |
| A turn's changes | `GetTurnChanges` → `TurnChanges` (the files), `ReadTurnFile` → `CommitFile` (one before and after the turn). For turns with a `TurnChanged` event |
| Changed files | `GetChangedFiles` → `ChangedFiles` (the files, and the default branch's name for `ChangesScope::Branch`), `ReadChangedFile` → `CommitFile` (one before and after). Paths are from the repository's top, `prefix` is the root in it |
| Terminals | `OpenTerminal`, `CloseTerminal`. What's typed and new sizes aren't commands but `ClientMessage`s, see below |

### Events

- `HostEvent`: `ProjectAdded`, `ProjectUpdated`, `ProjectRemoved`, `ThreadCreated`, `ThreadUpdated`, `ThreadRemoved`, `HarnessUpdated`. They carry the whole record.
- `ThreadEvent`, by what they're about:
  - Sessions: `SessionStarted` (also sent again when more is known about it), `SessionEnded`
  - Turns: `TurnStarted`, `TurnCompleted`, `TurnWithdrawn` (the message was taken back), `TurnChanged` (how much it changed, just before it ends; none if it changed nothing)
  - Items: `ItemStarted`, `ItemCompleted`
  - Approvals: `ApprovalRequested`, `ApprovalResolved`
  - Subagents: `SubagentUpdated`, `SubagentItem`
  - Background work: `BackgroundStarted`, `BackgroundFinished`
  - The goal: `GoalUpdated`, without a `goal` once it's met, given up or cleared
  - Others: `ContextUpdated`, `PromptSuggested`
- `ThreadDelta`: `Text`, `ToolOutput`. Streamed pieces of an item in progress.

## How it works

**A connection.** `Hello` → `Welcome` or `Rejected`. Then `Request` → `Response` with the same `RequestId`, in any order, and `Subscribe` per `Stream`:

- `Host`: a `HostSnapshot`, then `HostEvent`s. They have no `Seq`. A new snapshot can come any time and replaces everything.
- `Thread`: a `ThreadSnapshot`, then `ThreadEvent`s and `ThreadDelta`s. Events are numbered per thread, not per session. With `since` the host sends what came after it, or a snapshot if it can't.
- `Files` and `Git`: `FilesChanged` and `GitHead` for one `FileRoot`.
- `Terminal`: `TerminalOutput`, with a `TerminalFolder` whenever the shell is in another folder, then one `TerminalExited`. The `Seq` of an output is how many bytes the shell has printed up to its end; give the last one as `since` to go on from there. `reset` says older output is gone, so start with an empty screen.

**The reducer** (`state.rs`). `HostState` and `ThreadState` are the snapshots and also the client's model; host and clients run the same `apply`, so they can't disagree.

- `ThreadState::apply` ignores an event it already has and returns a `Gap` when one is missing: resubscribe with `since: state.seq`. An unknown event still moves `seq` on.
- `apply_delta` drops deltas for items that are finished or not there.
- `SessionStarted` with another model than the last session's (`Session::is_with`) clears `context`: the new one's is unknown.
- `SessionEnded` also ends what the session left open: items in progress and running subagents become `Interrupted`, its approvals, background tasks and the active turn go. With `EndReason::Stopped` or `Updated` that turn counts as interrupted. The goal stays, since it's part of the harness's conversation; a new session's `SessionStarted` drops it, and the harness reports it again if it's still there.
- `TurnChanged` goes in `changes`, by its turn. `TurnWithdrawn` removes the turn's items. `TurnCompleted` adds its usage and remembers interrupted turns.
- A suggested prompt is ignored while a turn runs, and the next turn clears it.
- A subagent is named by the `call` that started it. Its items live in its `SubagentState`, never among the thread's. `all_items` goes over both.

## Changing things

The steps across crates for a command, an event, an item kind or a thread field are in [architecture](../architecture.md#to-do-x-touch). In this crate:

- Peers with the same major version must understand each other. Bump the minor in `version.rs` for every addition.
- A new field: `#[serde(default)]`, skipped when empty. Events, projects and threads are stored as JSON by the host, so this also keeps old databases readable.
- A new enum that a peer receives: an `#[serde(other)] Unknown` variant (`ToolKind`: `Other`).
- An enum with data is tagged by `type`. Use struct variants only: a newtype around a tagged enum or a `Vec` fails at runtime, and a struct in a newtype variant must never have a field named `type`.
- A flag that makes a command do less must be a command of its own. An older host ignores the flag and does the whole thing; that's why `HideProject` isn't an option of `RemoveProject`.
- Add the new message to `tests/wire.rs`: to a `golden_*` test for its exact JSON and to `every_message_round_trips`.

## Gotchas

- An older host answers an unknown command with `Unsupported`; clients must cope.
- Deltas are never stored. The `ItemCompleted` after them has the full content.
- `HarnessId` is a string and `HostPath` isn't a `PathBuf`: the other side may know more harnesses or run another OS. `HostPath::as_path` is only for the host itself.
- File commands take paths relative to a `FileRoot`, with `/` between names. With a `thread_id` the root is that thread's worktree.
- `thread_id` in `CreateThread` and `ForkThread` and `message_id` in `SendMessage` make retries safe after a lost reply.
- `TerminalInput` and `ResizeTerminal` have no reply: requests run side by side on the host, which could mix up what was typed.
- `TerminalOutput::replay`: a client has had this output before and answered what it asks of a terminal. Don't answer again.
- An `Approval` with `questions` or `secret` isn't asking for permission.
- An `Approval` with `action` is one the agent asks for by itself (`request_approval`). It's answered like any other, but never for the session. A client from before 0.40 shows only its `title` and `detail`.
- `Approval::reason` is why the harness asks, `detail` what the call does. Ask `can_allow_for_session` instead of reading `once`: actions, questions and secrets can't be either.
- `Approval::computer_use` comes with an `action`, so a client that doesn't know it still shows a plain card.
- `ProvideSecret` is separate from `ResolveApproval` so that the value can't reach a harness or an event. `Secret` leaves it out of `Debug`.
- Values only go to the host. `Project::secrets` has the names, sorted, and `ContentBlock::Secret::path` is the host's to fill: it ignores one from a client, which could be any file.
- `HarnessInfo::fit` makes any `RunConfig` valid for a harness. `RunConfig::needs_restart` says whether a change needs a new process; access applies to a running one.
- A thread can change harness, so whose an item is comes from its `session_id`, not from `Thread::harness`. A session has one model: `Session::model_id` is comparable to a `ModelInfo::id`, `model` is whatever the harness reported.
- A `Handoff` item has a turn of its own, before the message it goes with. So a thread's last turn may have nothing said in it.
- A compaction is one item completed twice, the second time with the tokens left after it. So is a Codex command that outlived its turn, once it ends.
- A `BackgroundEnded` item has no turn if none was running.
- `ThreadState::background` is what runs now, by the call that started it. The call's own item is usually completed already, so its status doesn't tell.
- There's no command to set a goal: it's a message, `/goal` and what to reach, so a client needs to know which harness takes it.
- `Goal::checks` counts the checks that didn't find it met. How a goal ended is only in its `ItemKind::GoalChecked`, not in `GoalUpdated`. `GoalVerdict::Blocked` doesn't end it.
- `Thread::hidden` can have run out: read it with `is_hidden`.
- `MAX_ATTACHMENT` is sized so its base64 fits `MAX_FRAME`.

## Relay

`src/relay.rs`: what devices send each other through the relay, used by [`remote`](remote.md). Binary WebSocket messages are `RelayFrame`s, text ones `RelayControl`s. The relay reads only the header, which `server/src/relay/frames.ts` parses too; change both:

```text
version: u8 = 2 | kind: u8 | flags: u8 | reserved: u8 = 0 | peer: [u8; 16] | channel: u64 BE | payload…
```

- `FrameKind`: `Handshake`, `Chunk` and `Final` (`split_message` cuts a message into Noise-sized chunks), and `Abort`, an unauthenticated hint that the channel is gone.
- The sender sets `peer` to the destination; the relay overwrites it with the authenticated sender.
- A channel is `(peer, channel, initiator)`, so both directions can use one ID.
- In JSON a `ChannelId` is 16 hex digits: a u64 doesn't survive JavaScript numbers.
- Noise IK, with the controller as initiator. `prologue` binds account, both devices and channel, so a misrouted handshake fails.
- IK's first message can be replayed: admit nobody before the initiator's first transport message decrypts.
- Inside the encrypted channel, before any `ClientMessage`: `GateRequest` (`Open`, `PairingRequest`, `PairingReveal`) and `GateReply` (`Admitted`, `PairingRequired`, `PairingReveal`, `Paired`, `Denied` with a `DenyReason`).
- `PairingCode::new` is made from the handshake's hash and a `PairingNonce` from each side. Each side sends its `PairingNonce::commit` before it sees the other's nonce; without that, someone in the middle could search a million values for one that makes both codes match. A `PairingRequired` or `PairingRequest` without a commitment is from before 0.57 and must be refused, never paired the old way.
- `RelayControl`, relay to device: `Ready` (with the account's `DirectoryDevice`s and `RevokedKey`s), `Presence`, `DeviceUpdated`, `DeviceRevoked`, `Undeliverable`, `ChannelReset`, `GoingAway`.
- A new presence `epoch` means every channel with that device is gone.
- `close` has the WebSocket close codes; what the server sends them for is in [server](../server.md#relay).

## Tests

`cargo test -p protocol`

- `tests/wire.rs` pins the JSON. If it fails, the wire format changed. `unknown_variants_decode_instead_of_failing` covers the `Unknown`s.
- `tests/reducer.rs` runs `state.rs` over the scripted session in `tests/common/mod.rs`.
- `tests/noise.rs`: the handshake, its prologue and the pairing code.
