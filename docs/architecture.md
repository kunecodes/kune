# Architecture

How the crates fit together, and which files a change that spans them touches. Each crate's own map and gotchas are in [`docs/crates/`](crates/).

Views never call the host. They act through `client`, which speaks `protocol` messages over a `Transport`: a pair of in-process channels for this device's own host, an encrypted relay channel for another device's. Both ends run the same code either way, so whatever works locally works remotely unless `host/src/policy.rs` forbids it.

## Layers

Paths below are relative to `crates/`. Arrows point at what a crate depends on.

```text
kune ─► app_shell ─► sidebar, command_palette, notifications ─► workspace ─► thread_view ─► client ─► protocol
 │          ├──────► settings_ui ─► account, client, devices, project_icon, updater ─► client
 │          ├──────► git_history ─► workspace, project_icon ─► client
 │          └──────► terminal, file_view ─► client
 ├────► devices ─► account, client, identity, remote ─► protocol
 └────► host ─► mcp, identity ─► protocol
          └───► git, file_search, computer_use (no crates of ours)
```

- `protocol` depends on no other crate. `host`, `mcp` and `remote` have no GPUI; `identity` and `paths` don't either.
- Only `kune` depends on both `host` and `client`. `crates/kune/src/local_host.rs` joins them, and joins `host` to `devices`. Other crates use `host` only in tests.
- `devices` is the GPUI side of `remote`, and the only crate that adds remote hosts to `client`'s `Hosts`.
- `sidebar` opens `settings_ui`, through an action that `app_shell` handles, and adds and removes projects with its `FolderBrowser` and `remove_project`.
- Shared UI sits under the views: `ui` ─► `theme` ─► `settings` ─► `paths`. `markdown` and `diff` know nothing of threads. `model_picker` doesn't know `client`; `project_picker` and `project_icon` do.
- `settings_ui` uses `computer_use` only to list the apps the person can block, and for the permissions macOS wants (`Access`).
- `keymap` depends only on `settings`. The crates that own commands register them with it.
- `server/` shares no code with the crates. It parses the relay frame header and speaks `RelayControl` by hand, see [Relay](crates/protocol.md#relay).

## Threads and runtimes

| Where | What runs there |
| --- | --- |
| GPUI main thread | Every view and entity, and each `Client`'s loop. Never block it. |
| GPUI background executor | File reads, highlighting, image decoding, the account's HTTP calls. |
| `kune-host` and its `kune-host-worker` threads | A multi-thread tokio runtime (`host/src/host.rs: run`): one task per connection, one owner task per thread, the harness processes, the MCP listener. |
| tokio's blocking pool, in the host | SQLite and `Core`, always through `host/src/shared.rs: Shared::with`. |
| `kune-relay` | A single-thread tokio runtime with the link and its channels (`remote/src/link.rs`), only while signed in. |
| `terminal-read`, `-write`, `-wait` | Three threads per open terminal (`host/src/terminals.rs`), as each blocks on the shell. |
| Short-lived threads | The sign-in's loopback listener (`account`), an update's download and handoff (`updater`), and `kune-host-shutdown` at quit. |
| Child processes | One agent per session: `claude`, `codex app-server` or `grok agent stdio`. A shell per open terminal. |

`client` uses only tokio's `sync` channels, which need no runtime, so nothing in the UI may assume a tokio runtime is there.

## State on disk

All paths come from [`paths`](crates/paths.md). The home folder is `~/.kune` (`~/.kune.dev` in debug builds, `KUNE_HOME` overrides both).

| File | Owner | Holds |
| --- | --- | --- |
| `settings.json` | `settings`: `SyncedSettings` | Preferences that would follow the account |
| `themes/` | `theme` | The user's own themes, and a `README.md` on their format |
| `device.json` | `settings`: `DeviceSettings` | This device's window, tabs, layout, CLI paths |
| `drafts.json` | `thread_view/src/drafts.rs` | Unsent messages |
| `unsaved.json` | `file_view/src/unsaved.rs` | Edits to files that aren't saved |
| `account.json` | `account/src/store.rs` | Who's signed in |
| `identity/device.json`, `identity/device.key` | `identity` | Device ID and name; the private key on macOS, elsewhere only its fallback |
| `identity/refresh-token` | `account/src/store.rs` | The account's refresh token, on macOS only |
| `identity/remote.json` | `remote/src/trust.rs` | Who may control this device, and which hosts it controls |
| `data/host.db` | `host/src/store.rs` | Projects, threads and every thread event, as JSON rows; samples of how much of the agents' limits is used |
| `data/attachments/`, `data/secrets/`, `data/worktrees/` | `host` | Files sent to agents; secrets handed to them (cleared at start); worktrees by default |
| `data/project-secrets/` | `host` | The projects' saved secrets, a folder per project; their names are in the database |
| `data/speech_models/` | `voice` | The downloaded speech models |
| `cache/link_previews/` | `link_preview` | Titles and icons of linked pages |
| `logs/`, `app.lock`, `app.sock` | `logging`; `kune/src/single_instance.rs` | |

The device's private key and the account's refresh token are in the OS keychain, under `paths::keychain_service()`, except on macOS, where they're [files](crates/identity.md#gotchas).

A thread has no stored state besides its events: `Store::thread_state` replays them through `protocol`'s reducer.

## Flows

### App start to the first snapshot

1. `kune/src/main.rs: main`: `paths::ensure_dirs`, `logging::init`, `single_instance::acquire`, `Identity::load_or_create`, then the GPUI app and each crate's `init`. The order matters, see [`kune`](crates/kune.md).
2. `kune/src/local_host.rs: init` builds a `HostConfig` from the settings and calls `host/src/host.rs: Host::start`, which opens the `Store`, loads `Core` and binds the MCP listener. Then `client::init` gets an `InProcessTransport` around it.
3. `client/src/client.rs: run` → `session` connects and sends `Hello`; `host/src/connection.rs: serve` answers `Welcome`.
4. `client.rs: subscribe_all` subscribes to the host stream; `connection.rs: subscribe_host` answers with a `HostSnapshot`.
5. `client.rs: apply_run` → `HostStore::apply_snapshot` → `HostStoreEvent::Snapshot`. Now `workspace/src/workspace.rs` restores its tabs (`Workspace::restore`), and the sidebar has its projects.

Meanwhile `host/src/providers.rs: load` looks up which agents are installed and signed in; they arrive as `HarnessUpdated`.

### Sending a message until its answer shows

1. `thread_view/src/thread_view.rs: ThreadView::send` empties the composer (`take_outgoing`). While the agent works, the `follow_up` setting decides between queueing, steering and interrupting.
2. `try_send`: a draft first becomes a thread (`Client::create_thread`, or `fork_thread` if it continues one; then `become_thread`), then `Client::send_message`. The view picks both IDs, so `retry` can't send twice.
3. `client.rs: request` sends it and waits for the `Response` with its `RequestId`.
4. `host/src/connection.rs: serve` → `policy.rs: check` → `commands.rs: handle` → `Core::owner` → the thread's `Owner::command` in `host/src/thread.rs`.
5. `Owner::start_session` takes the agent started while the user typed, or starts one (`warm.rs: take_or_launch` → `Harness::start`). The early start is `ThreadView::prepare` → `PrepareSession` → `warm.rs: prepare`.
6. `harness/process.rs: Process::run` writes to the CLI and gives each line of its output to the adapter's parser (`harness/claude_code/parser.rs`, `harness/codex/parser.rs`, `harness/grok/parser.rs`), which makes `ThreadEvent`s and `ThreadDelta`s.
7. `Owner::on_output` → `emit` stores the event, applies it and broadcasts it; text goes through `buffer_delta` and `flush` and is never stored. `sync_status` passes a new status on to the host stream.
8. `connection.rs: forward_thread` → `client.rs: apply_run` → `ThreadStore::apply_event` / `apply_delta` → `ThreadStoreEvent`.
9. `ThreadView::on_store_event` marks rows dirty; `sync_blocks` turns items into rows (`blocks.rs: blocks`) and splices the list; `timeline.rs: render_block` draws them.

The reply to `SendMessage` only says the host took it. Everything on screen comes from events, except the message itself until its item arrives (`ThreadView::show_echo`), as steps 4 to 7 can take seconds.

If the agent wasn't there for all of the conversation, because the thread went to another model or continues another thread, `Owner::hand_off` sends what it missed along with the message: [a handoff](crates/host.md#a-handoff).

### An approval

1. The adapter's parser emits `ApprovalRequested`; `Owner::emit` → `current_status` makes the thread `AwaitingApproval`, which the sidebar and `notifications/src/notifier.rs` react to.
2. `ThreadView::shown_approval` takes the thread's first pending approval, or a child thread's (`sync_children`), and shows its card.
3. `ThreadView::answer` → `send_answer` → `Client::resolve_approval` → `Owner::command` → `HarnessInput::ResolveApproval` → the adapter answers the CLI and emits `ApprovalResolved`, which removes the card.

Kune's own tools ask the same way with no harness involved: `host/src/mcp_backend.rs: approve` → `ThreadHandle::ask` → `Owner::show_ask`, answered by `answer_ask`. A secret comes back through `ProvideSecret` → `Owner::provide_secret`, so it never reaches the harness or the store. The first use of an app is asked from `McpBackend::window` ([Using apps](crates/host.md#using-apps)).

### A project's secret

1. Saved from the project's settings, a paste into the composer (`ThreadView::catch_secrets`) or a `request_secret` card: `Client::save_secret` → `commands::save_secret` writes the file, then adds the name to `Project::secrets` and emits `ProjectUpdated`. No command gives a value back.
2. Mentioned with `@`, it's a `ContentBlock::Secret` with only a name. `commands::find_secrets` puts the file's path in as the message arrives, and each harness's `wire.rs` adds `secrets::note`, which tells the agent where it is and how to use it.
3. On a `request_secret` card, `ProvideSavedSecret` answers with that file.

### Updating

1. `updater/src/updater.rs: Updater::check` finds a newer release; `app_shell/src/update.rs: update_button` shows it.
2. The button → `settings_ui/src/updates.rs: UpdateButton`, which asks if threads are working, → `Updater::update` → download, signature, swap → `UpdaterEvent::Restart`.
3. `kune/src/restart.rs: hand_over` stops the host and starts the new process, whose `take_over` takes the window. Details in [`kune`](crates/kune.md#restarting-into-an-update).

### Opening a thread

1. Sidebar, palette, notification or a card in the timeline → `workspace.rs: Workspace::open_thread`, which picks the tab, → `create_view` → `ThreadView::new` → `ThreadView::open`.
2. `Client::open_thread` returns the shared `ThreadStore` and subscribes to `Stream::Thread`.
3. `connection.rs: forward_thread` → `Shared::owner` starts the thread's owner task if needed (it replays the thread from the store) → `Owner::subscribe` gives a `ThreadSnapshot`, or the events missed since `since`.
4. `ThreadStore::apply_snapshot` → `ThreadStoreEvent::Reset` → the timeline is rebuilt.

### Typing in a terminal

1. `app_shell/src/right_sidebar.rs: active_terminal` makes a `TerminalView` (`terminal/src/view.rs`), whose first layout calls `Client::open_terminal`.
2. `client/src/terminal.rs: open` sends `OpenTerminal` → `host/src/terminals.rs: Terminals::open` starts the shell in a PTY. Then it subscribes to `Stream::Terminal`.
3. A key → `TerminalView::type_in` → `Terminal::input` → `ClientMessage::TerminalInput` → `connection.rs: serve` → `Terminals::input` → the `terminal-write` thread.
4. The `terminal-read` thread adds what the shell prints to its `Log`; `Terminals::forward` sends it as `TerminalOutput`.
5. `client.rs: apply_run` → `TerminalEvent::Output` → `Emulator::feed` → the next frame.

### Opening a file

1. A click in the file tree or its search (`app_shell/src/file_tree.rs: open_file`) goes straight to `Workspace::open_file`. A link in a message or a tool row's button goes through `client/src/file_links.rs: FilePlace`, which finds the path in the thread's folder and the line, and `ThreadViewEvent::OpenFile`. Inline code in a message does the same once the host has found [its file](crates/thread_view.md#inline-code-becomes-a-link). A link in a previewed Markdown file is a `FileViewEvent::Open`, which goes to `RightSidebar::open_file` directly.
2. `WorkspaceEvent::OpenFile` → `app_shell/src/workbench.rs: Workbench::open_file` shows the right sidebar → `RightSidebar::open_file` goes to the file's tab, or makes one with a `FileView`.
3. `file_view/src/view.rs: load` → `Client::read_file` → `host/src/files.rs: read`.
4. The view's `FileWatch` says when the file changes, and it loads again.

### Saving a file

1. `file_view/src/edit.rs: save` → `Client::write_file` with the version the file was read with → `host/src/files.rs: write`, which writes only over that version.
2. If the file is another by now, nothing is written: the view loads it, merges the two and saves again, or asks. [How it merges](crates/file_view.md#how-it-works).
3. `FileViewEvent::Saved` or `SaveFailed` tells `RightSidebar`, which may be waiting to close the tab.

### Looking at a repository's history

1. The History tab (`app_shell/src/right_sidebar.rs: active_history`) is a `HistoryView`, which follows the active tab's folder or shows a picked project.
2. `git_history/src/view.rs: load` → `Client::repository`, `list_branches` and `list_commits` → `host/src/history.rs` → `git/src/log.rs`, which runs `git log`.
3. A click on a commit → `git_history/src/details.rs: open_commit` → `Client::commit_details`, and a click on a file in it → `Client::read_commit_file`, both sides of its diff.

### Looking at what changed

1. The Changes tab (`app_shell/src/right_sidebar.rs: active_changes`) is a `ChangesView`, which follows the active tab's folder and thread.
2. `git_history/src/changes.rs: load_if_stale` → `Client::changed_files` with a `ChangesScope` → `host/src/changes.rs: list` → `git/src/changes.rs` for the files as they are now, or `host/src/checkpoints.rs` for turns.
3. Drawing a file that's open → `read_if_stale` → `Client::read_changed_file`, both sides of its diff.
4. `FileWatch` and `GitWatch` say when it may be different by now, and it loads again if it's on screen.

### Adding a file to the chat

1. The file viewer's right-click menu or shortcut emits `FileViewEvent::AddToChat` with the selected lines → `RightSidebar` passes it on as a `Mention` → `app_shell/src/workbench.rs` makes room for the chat if the sidebar is maximized → `Workspace::mention`. The file tree's Add to Chat calls that directly.
2. `Workspace::mention` refuses files of another device. A file of another project or worktree goes in by its whole path, as the agent looks for others in its own folder.
3. `ThreadView::mention_path` puts a pill in the composer, and sending makes it a `ContentBlock::FileRef`.
4. Each harness's `wire.rs` writes that its own way. Claude Code reads `@src/a.rs#L40-52` itself, and finds nothing for `@src/a.rs:40-52`.

### A remote device connects and sends a command

1. On both devices, `devices/src/lib.rs: sync_account` → `start_link` → `remote/src/link.rs: Link::start` opens a WebSocket to `GET /relay/v1` (`server/src/relay/relay.ts`) while signed in.
2. On the controller, `sync_hosts` adds a `Client` with a `RelayTransport` to `Hosts` for every paired host.
3. That client's `run` → `devices/src/transport.rs: RelayTransport::connect` → `Link::dial` → `remote/src/channel.rs: dial`, a Noise handshake through the relay.
4. On the host, `link.rs: route` → `channel.rs: accept` proves the peer's key, and `gate.rs: TrustGate` checks it against `remote.json`. Unknown devices go through [pairing](crates/remote.md#how-it-works).
5. Once admitted, `Gatekeeper::connect` calls the `ConnectHost` made in `kune/src/local_host.rs: remote_callers` → `Host::connect_as(Caller::Remote)`. From there it's the same `connection.rs: serve` as a local client.
6. Commands take the same path as above; `policy.rs: check` refuses the few a remote caller may not use.

## To do X, touch

In order. The compiler finds most of the matches you miss; the steps it can't find are in bold.

**A protocol command**

1. `protocol/src/command.rs`: `Command`, and `Reply` if it answers with something new. **`protocol/src/version.rs`: bump the minor.** **`protocol/tests/wire.rs`**: pin its JSON.
2. `host/src/policy.rs: check`: whether remote devices may use it. If they may not, add it to `host/tests/callers.rs`.
3. `host/src/commands.rs: handle`. If it's for a running thread, also `ThreadCommand` and `Owner::command` in `host/src/thread.rs`.
4. `client/src/client.rs`: a typed method. **An older host answers `Unsupported`; decide what the caller sees then.**
5. The view that calls it, and a test in `host/tests/`.

**A thread event or item kind**

1. `protocol/src/event.rs` (`ThreadEvent`) or `protocol/src/model.rs` (`ItemKind`, `ToolKind`). **Version and `tests/wire.rs`.**
2. `protocol/src/state.rs: ThreadState::apply`, with a case in `protocol/tests/reducer.rs`. **Events are stored forever: old ones must still decode and replay.**
3. Who emits it: the parsers under `host/src/harness/`, or `host/src/thread.rs`.
4. `client/src/thread_store.rs: apply_event`: which `ThreadStoreEvent` it becomes.
5. `thread_view/src/blocks.rs` (how it groups), `timeline.rs: render_block` (how it looks), `tools.rs` (a tool call's words). **`ThreadView::row_text`, for copying.**
6. `mcp/src/tools.rs: entry`, what other agents see of it in `read_thread`, and `host/src/handoff.rs`, what an agent taking over is told of it.

A host event instead: `HostEvent`, `HostState::apply`, `Core::emit`, `client/src/host_store.rs`, then its subscribers in `sidebar`, `workspace`, `notifications` and `project_icon`.

**A field on a thread**

1. `protocol/src/model.rs: Thread`, **with `#[serde(default)]` and skipped when empty**. Threads are stored as JSON, so that's also the migration. Version and `tests/wire.rs`.
2. `host/src/commands.rs: create_thread`, and a command that changes it through `update_thread`.
3. The `Thread { … }` literals in tests (`client`, `host`, `mcp`, `notifications`).
4. Who shows it, usually `sidebar/src/model.rs` and `row.rs`. `HostStore` hands out whole threads, so `client` needs only the command's method.

**A setting**

1. `settings/src/synced.rs: SyncedSettings`, or `settings/src/device.rs: DeviceSettings` if it's about this machine. Its default goes in the `Default` impl.
2. `settings_ui/src/categories.rs`: a row in `Category::items`, with the words it's searched by.
3. Read it with `cx.settings()`. **A view that keeps something derived from it must observe the global** (`cx.observe_global::<SyncedSettings>`).
4. If the host needs it: `host/src/config.rs: HostConfig`, a setter on `Host`, the value in `Core` (`host/src/shared.rs`), **and `kune/src/local_host.rs`, both at start and in its observer**. The host never reads settings, and a setting the caller should decide per request travels in the command instead (`suggest` in `SendMessage`).

**A harness feature**

1. `host/src/harness.rs`: a method on `Harness` with a default that says it's unsupported, or a field of `StartOptions`, or a `HarnessInput`.
2. `harness/claude_code.rs`, `harness/codex.rs` and `harness/grok.rs` with their folders, and `harness/fake.rs` so it can be tested without a CLI.
3. If the UI must know who has it: a flag on `HarnessInfo` in `protocol/src/model.rs`, like `skills`. Views go by the flags. The exceptions are per-CLI lists and words: `thread_view/src/commands.rs` (slash commands), `thread_view/src/tools.rs` and `settings_ui/src/providers.rs`.
4. If it changes how the process starts: `LaunchSpec` and `Wanted` in `host/src/warm.rs`, **or an agent started early is used without it**.

**An MCP tool**

1. `mcp/src/tools.rs`: an entry in `TOOLS`, its schema and its arm in `call`. `INSTRUCTIONS` in `mcp/src/jsonrpc.rs` if agents should know when to reach for it.
2. If it needs the host: a method on `Backend` (`mcp/src/lib.rs`), implemented in `host/src/mcp_backend.rs`, and in the fake in `mcp/src/tests.rs`.
3. **`thread_view/src/tools.rs: kune_tool`**: its words in the timeline; a body of its own in `timeline.rs: tool_body`.

**A UI command with a shortcut**

1. Its action in the owning crate's `actions!` (`app_shell/src/lib.rs` for the whole window, `thread_view/src/lib.rs` for a thread).
2. `keymap::register` in that crate's `init`. It shows up in the Keyboard settings and the palette by itself. **Never `cx.bind_keys`**, or it can't be rebound. If a terminal should keep the key from its shell, see `SHELL_KEYS` in [`terminal`](crates/terminal.md).
3. `.on_action` in the view that handles it (`app_shell/src/app_shell.rs`).
4. Show its keys with `keymap::keys_for`, never as fixed text.

**A wire change to the relay**: `protocol/src/relay.rs`, `remote`, the fake in `remote/tests/common/fake_relay.rs`, and `server/src/relay/`. See [server](server.md#relay).
