# host

The host owns projects, threads and their harness sessions, and serves [`protocol`](protocol.md) clients. No GPUI. It runs on its own thread with its own multi-threaded tokio runtime, so it can later move into a separate daemon unchanged.

Clients only ever talk to it in protocol messages, over a `Connection`. There is no separate Rust API for the UI: the in-process app and a remote client speak the same protocol.

Stripped back to a skeleton on 2026-12-13 and being rebuilt one feature at a time. Working so far: startup, shutdown, in-process connections, the handshake, pings, the SQLite store, projects (`CreateProject`, `RemoveProject`, `GetProjectIcon`), attachments (`UploadAttachment`, `GetAttachment`), thread records (`CreateThread`, `RenameThread`, `ArchiveThread`; no worktrees), the host stream, running threads (`SendMessage`, `Interrupt`, `StopThread`, `ResolveApproval`, `ListHarnesses`, thread streams) on the `Harness` session interface, and the providers (each harness's CLI: where it is, its version and the latest, who's signed in, signing in and out, updating), with three harnesses: `ClaudeCode`, `Codex` (its CLI only so far: no sessions yet) and the `FakeHarness`.

## API

```rust
let config = HostConfig::new(identity, paths::host_db_file())
    .harness(ClaudeCode::new(device.harness_path("claude_code")))
    .harness(Codex::new(device.harness_path("codex")));
let host = Host::start(config)?;
let conn: Connection = host.connect();
host.shutdown().await;
```

- `HostConfig { identity, db_path, attachments_dir, harnesses }`: everything the host needs from outside. The app fills it; the host never reads the `settings` crate. `identity` gives the `host_id` and `host_name` in `Welcome`; `db_path` is the SQLite file (its directory must exist); `harnesses` are the agents threads can run, keyed by `info().id`. `.harness(h)` adds one. `attachments_dir` is where uploaded attachments go (default: `attachments` next to `db_path`; `.attachments_dir(dir)`); `Host::start` creates it. `stop_grace` (default `HostConfig::STOP_GRACE`, 5 s; `.stop_grace(d)`) is how long a stopped session gets to exit before it's dropped.
- `Host::start(config) -> Result<Host, HostError>`: opens the store, loads projects and threads, builds the runtime and runs it on a thread named `kune-host` until shutdown.
- `Host::connect() -> Connection`: a new in-process connection, served by its own task in the host runtime. After `shutdown` the connection closes immediately.
- `Host::set_harness_path(harness, path)`: which binary a harness runs (`None` looks it up on `PATH`), as config from the app rather than a protocol command. Calls `Harness::set_path`, sends `HarnessUpdated`, then checks it again ([Providers](#providers)). Running sessions keep their binary. Unknown harnesses are ignored.
- `Host::shutdown(&self)` (async, any executor; only the first call waits): shuts the runtime down (5 s timeout), which drops every connection, thread owner and harness task, checkpoints the store's WAL, and resolves once the host thread is done. Every open connection's `rx` then returns `None`. Dropping a `Host` also stops it, without waiting.
- `Connection { tx: mpsc::Sender<ClientMessage>, rx: mpsc::Receiver<HostMessage> }`: bounded tokio channels (256). `tokio::sync` doesn't need a tokio runtime, so GPUI's executor can use them directly. This is the in-process transport; other transports bridge onto it.
- `HostError` → `ErrorCode`: `Unsupported` → `Unsupported`; `InvalidRequest` → `InvalidRequest`; `InvalidState` → `InvalidState`; `NotFound` → `NotFound`; `Harness(NotInstalled)` → `InvalidState`; `Harness(Unsupported)` → `Unsupported`; `Harness(InvalidCode)` → `InvalidRequest`; `Store`, other `Harness` errors, `Attachment` (writing an upload failed), `Stopped`, `Runtime`, `Spawn` → `Internal`. `From<HostError> for ProtocolError` is the only place host errors cross into the protocol. `Internal` failures of a request are logged with their source chain.

## State

`Shared` (`shared.rs`) is an `Arc<Mutex<Core>>`. `Core` holds the `Store`, the in-memory `HostState` (projects and threads, loaded from the store at start), a `broadcast::Sender<HostEvent>` (capacity 256), the harnesses, each harness's `HarnessStatus` (in memory only) and sign-in in progress, and the thread owners.

- `Core::harness_info(id)` is the harness's own `info()` (taking only `status.path` from it) with the status the host keeps; `harness_infos()` all of them, sorted by ID. `update_status(id, change)` applies `change` and sends `HarnessUpdated` with the merged info, changed or not, since the harness's own info (its version, where it is) may have.

- `Shared::with(f)` runs `f(&mut Core)` on `spawn_blocking`, since it may touch SQLite. It returns `Stopped` if the runtime is shutting down and re-raises panics.
- A command changes things in this order, all under the lock: write to the store, then `Core::emit(event)`, which applies the event to `HostState` and broadcasts it. So no client sees a change a crash would lose.
- `Core::subscribe()` returns the `HostState` snapshot and a new broadcast receiver together, under the same lock, so the receiver gets exactly the events after the snapshot. The snapshot's `harnesses` is filled in then, from each harness's `info()` (so it has the version once known, and each harness's models).
- At start, threads stored as `Running` or `AwaitingApproval` are set back to `Idle`: no session outlives the host.

## Threads

Each thread has one owner (`thread.rs`): a task that holds the thread's `ThreadState`, its live broadcast and its harness session. Everything that changes the thread goes through the owner's loop one thing at a time, so it's the only writer of the thread's events and nothing races.

- Recording an `ItemCompleted` stamps the item's `completed_at` with the time it's recorded, unless the harness set one.

- `Core::owner(thread_id)` (`Shared::owner`) returns the thread's `ThreadHandle`, starting the owner on first use: it loads the thread's events from the store (`Store::thread_state`), looks up the thread's harness, and takes the worktree or project folder as `cwd`. An unknown thread is `NotFound`.
- `Core` keeps the only lasting handle. The owner runs until that handle is dropped, which happens when the thread is removed (`Core::emit` prunes the owners on `ProjectRemoved` / `ThreadRemoved`), or until the runtime stops. There's no idle shutdown and no generation counting: an owner never stops while its thread exists, so there's never a stale one to tell apart. Other handles (a request in flight) are short-lived clones; a request that finds the owner gone gets `NotFound`.
- On start, the owner ends sessions the log still has open (`SessionEnded { Stopped }`): they ended with the host that ran them. The reducer then marks their in-progress items `Interrupted` and clears the turn.
- Every event is numbered (`state.seq + 1`), appended to the store, applied to the state, then broadcast as `HostMessage::ThreadEvent`. Deltas are applied and broadcast as `ThreadDelta`, never stored.
- `SendMessage`: every `ContentBlock::Attachment` must be a file inside `attachments_dir`, else `InvalidRequest` (the harness reads them from disk). - `SendMessage`: refused with `InvalidState` while a turn runs, or after a message was sent and its turn hasn't started yet (so two quick messages can't queue up). Without a session it starts one: `Harness::start` with a new `SessionId`, `resume` set to the last session's `harness_session_id`, and the thread's `config` fitted to its harness (`Core::run_config`, `HarnessInfo::fit`: a thread with no pick runs the harness's default model at High), then `SessionStarted`. If a session is up but was started with another model, effort or fast mode (`RunConfig::needs_restart`; the thread's `config` changed since), it's stopped first (`Stop`, waiting up to `stop_grace` for its `Exited`; there's no turn, so nothing is cut short) and a new one resumes the conversation on the new config. Only the access differing doesn't restart it: the session gets `SetAccess` instead. Any `SessionInfo` the harness already sent (Claude Code reports its session ID right away) goes into that first `SessionStarted` instead of a second one; the first other output is handled after it. The session stays up between turns. A thread whose harness isn't registered gets `InvalidState("harness … is not available")`.
- `Interrupt`: asks the harness to end the running turn; `InvalidState` if no turn is running. A harness that ignores it keeps the turn going; `StopThread` is the way out. `ResolveApproval`: `NotFound` unless the approval is pending, `InvalidState("approval … is already answered")` if an answer was already passed on and the harness hasn't resolved it yet (so two clients answering at once reach the harness once). The harness sends `ApprovalResolved`; the owner never resolves an approval itself. Pending approvals end with the turn (the harness denies them) or the session (the reducer drops them), and the status follows. Input goes to the harness with `try_send` (`InvalidState` if its buffer is full), since waiting on the harness while it waits for us to read its output would hang both.
- `StopThread` (`ThreadHandle::stop`): sends `Stop` and answers once the session has ended, so by the reply the thread is `Idle`, `SessionEnded` is stored and the turn's in-progress items are `Interrupted`. A session that hasn't exited after `HostConfig::stop_grace` (5 s) is dropped (dropping `input` must end an adapter's process) and recorded as `SessionEnded { Stopped }`. While stopping, more `StopThread`s wait for the same end, `Interrupt` is a no-op, and `SendMessage` / `ResolveApproval` are `InvalidState("the session is stopping")`. Without a session it's `Ok` at once. The owner keeps running, and the next message starts a new session.
- Session output: `Event`s are recorded as they are (session events from the harness are ignored with a warning); `SessionInfo` updates the session and records it again as `SessionStarted` (the reducer upserts); `Exited(reason)` records `SessionEnded`. If the output closes without `Exited`, the session ended as `Crashed`.
- Status: the owner works out `AwaitingApproval` (pending approvals), `Running` (a turn, or one requested), `Errored` (the last turn `Failed` or the last session `Crashed`, until the next turn starts) or `Idle`, and on a change updates the thread record (status and `updated_at`) and sends `ThreadUpdated`.

## Commands

- `CreateProject { root, name }`: `root` must be an absolute path to a directory, or the error is `InvalidRequest`. Projects don't have to be git repos. If `root` is inside a git work tree, the project gets the repo root from `git rev-parse --show-toplevel`. Otherwise (no repo, git not installed, or git failing) the project gets `root` itself. The root always has native separators (git prints `C:/…` on Windows). The name is the trimmed `name`, or the root's folder name if that's empty or missing. A root that's already a project is `InvalidState`. On success: stored, `ProjectAdded`, and `Reply::Project`.
- `RemoveProject { project_id }`: `NotFound` if it doesn't exist. Otherwise it's deleted, then `ProjectRemoved`, then `Reply::Ok`. The project's threads and their events go too (`ON DELETE CASCADE`), and so do their owners, stopping any session. Clients drop the threads on `ProjectRemoved` through the shared reducer, so there are no separate `ThreadRemoved` events.
- `GetProjectIcon { project_id }`: `NotFound` for an unknown project. Otherwise `Reply::ProjectIcon` with the best icon file in the project folder, or `None`. Read fresh each time, nothing cached (`project_icon.rs`, on `spawn_blocking`). It looks in the root and common folders (`public`, `static`, `app`, `src/app`, `assets`, `assets/logo`, `images`, `src-tauri/icons`, `.github`, `docs/public`, …, plus `public`, `static`, `app`, `src/app` and `assets` of each package under `apps/` and `packages/`, up to 32 each) for files named `favicon`, `icon`, `app-icon`, `logo`, `logomark` or `apple-touch-icon`, also with a `-` / `_` / `.` / `@` suffix (`favicon-32x32.png`, `logo.dev.svg`), in svg, png, ico, webp or jpg, non-empty and at most 512 KiB. The best is picked by name (in that order, exact before suffixed), then format (in that order), then folder (in that order).
- `UploadAttachment { name, data }` (`attachments.rs`, on `spawn_blocking`): decodes the base64 and writes it to `<attachments_dir>/<uuid v7>/<name>`, a folder per upload so the file keeps its name (the agent sees it). The name is cut to its last path part, with characters Windows refuses replaced by `_`, trimmed of spaces and dots, at most 120 characters (keeping the extension), `attachment` if nothing's left. Over `MAX_ATTACHMENT` (10 MiB), or not base64, is `InvalidRequest`. The media type is sniffed from the bytes for PNG, JPEG, GIF and WebP, else guessed from the extension (a name claiming one of those four without its bytes is `application/octet-stream`), and `AttachmentKind::of` it is the kind. Replies `Reply::Attachment`. Nothing is cleaned up yet.
- `GetAttachment { path }`: `Reply::AttachmentData` with the file's media type and base64 bytes. Only for files inside `attachments_dir` (both canonicalized), so a client can't read anything else off the host this way; anything else, or a missing file, is `NotFound`.
- `CreateThread { project_id, harness, title, worktree, config }`: `NotFound` if the project doesn't exist; `worktree: true` is `Unsupported` for now. The harness isn't checked here (`SendMessage` checks it). The thread gets the trimmed `title` or `DEFAULT_THREAD_TITLE`, `Idle`, not archived, no worktree, the `config` as given, and `created_at = updated_at = now`. Then it's stored, `ThreadCreated`, and `Reply::Thread`.
- `RenameThread { thread_id, title }`: an empty title (after trimming) is `InvalidRequest`. `ArchiveThread { thread_id, archived }` sets the flag. For both, an unknown thread is `NotFound`. A real change bumps `updated_at`, is stored, sends `ThreadUpdated`, and replies `Reply::Thread`. A no-op (same title, already in that state) replies with the thread unchanged and sends nothing. Archiving also stops the thread's session, if its owner was started, before replying (the reply's thread is from before the stop); failing to stop is only logged.
- `SetThreadConfig { thread_id, config }`: stores the config as given (fitted only when a session starts) and sends `ThreadUpdated`, like a rename but without bumping `updated_at`, so the thread keeps its place in the sidebar. A new access level reaches the running session at once, mid-turn too (`ThreadCommand::SyncAccess` to a started owner: the fitted access as `SetAccess`, if it differs from the session's; failing is only logged). The rest waits for the next message (see [Threads](#threads)).
- `SendMessage { thread_id, content }` (empty `content` is `InvalidRequest`), `Interrupt`, `ResolveApproval`: go to the thread's owner (see [Threads](#threads)) and reply `Reply::Ok` once it has passed the input on, not when the turn ends. `StopThread` replies `Reply::Ok` once the session has ended.
- `ListHarnesses`: `Reply::Harnesses` with each registered harness's `info()`, sorted by ID.
- `ListSkills { harness, project_id }`: an unregistered harness or unknown project is `NotFound`; a harness without `info().skills` answers none. Otherwise `Harness::skills(root)` reads them off the runtime; `Reply::Skills`.
- `GenerateText { harness, model, prompt }`: a blank `prompt` is `InvalidRequest`, an unregistered harness `InvalidState`. The model is fitted to the harness (`model: None` is its default) at `Low` effort where the model takes it, then `Harness::generate` answers; `Reply::Text`. A harness that isn't installed is `InvalidState`, a failed answer `Internal`.
- `RefreshHarnesses`, `SignIn`, `SubmitSignInCode`, `CancelSignIn`, `SignOut`, `UpdateHarness`: see [Providers](#providers).
- `Unknown`: `Unsupported`.

`git.rs`: `run(cwd, args)` (trimmed stdout, or `GitError::Failed { args, stderr }`) and `toplevel(path)`. It uses `tokio::process` with `kill_on_drop`, and `CREATE_NO_WINDOW` on Windows so no console window flashes.

## Providers

`providers.rs`: each harness's CLI, for the settings' Providers page. The host keeps a `HarnessStatus` per harness (not stored: it's checked again after a restart) and sends every change as `HarnessUpdated`. A harness does one thing at a time: its `activity` says what.

- `RefreshHarnesses { harness }` (`None`: all; an unregistered one is `InvalidState`): for each harness not busy, `activity: Checking`, then `Harness::check()` and `latest_version()` together; then `checked`, the account and the error from the check, and the latest version (kept as it was if asking failed, which is only logged), and `activity` cleared if it's still `Checking`. A busy harness is skipped (what it's doing checks again when done). Replies once every check is done.
- `SignIn { harness }`: refused with `InvalidState` ("Fake is signing in") while the harness is signing in or out or updating, not while checking. Sets `SigningIn { url: None }` and clears the error, replies `Ok`, then runs `Harness::sign_in()`. Once the page is up: `SigningIn { url, takes_code }`, keeping the `SignIn`'s code submitter. When `done` resolves: `activity` cleared, the error set if it failed, and on success a check (for the account). Each sign-in has a token, so a stale task can't end a newer one.
- `SubmitSignInCode { harness, code }`: passes the code to the sign-in's submitter and replies once it's taken; `InvalidState` without a sign-in waiting for a code, `InvalidRequest` (`HarnessError::InvalidCode`) for a code it refuses. The sign-in's `done` then finishes it.
- `CancelSignIn { harness }`: drops the sign-in (ending the CLI's process) and clears `activity`; `Ok` without one too.
- `SignOut { harness }`: refused while busy like `SignIn`; `SigningOut`, `Harness::sign_out()`, `activity` cleared with the error if it failed, a check, then the reply (the error, if it failed).
- `UpdateHarness { harness }`: refused while busy; `Updating`, replies `Ok`, then `Harness::update()` (logged if it fails), `activity` cleared with the error, and a check (for the new version).
- A harness that can't do one of these answers `HarnessError::Unsupported` ("Fake can't sign in from Kune", `Unsupported`), recorded as the error.

## Harnesses

`harness.rs` is the interface between the host and an agent CLI: sessions, one-off text generation, and the CLI itself (checking, signing in and out, updating).

- `trait Harness: Send + Sync + 'static`: `info() -> HarnessInfo`, `start(StartOptions) -> Result<HarnessSession, HarnessError>`, `generate(GenerateOptions) -> Generation`. Called inside the host runtime, so an adapter can `tokio::spawn` its tasks. Sessions talk over channels rather than async methods, so `dyn Harness` works without `async-trait`. Of `info().status`, the host only reads `path`.
- CLI methods, each with a default for a harness without that: `check() -> HarnessFuture<HarnessCheck { account, error }>` (also looks for the CLI again, since it may have been installed or moved; default: nothing to report), `latest_version() -> Result<Option<String>>` (default `None`), `sign_in() -> Result<SignIn>` (resolves once the page is up), `sign_out()`, `update()` (default: `Unsupported`), `set_path(Option<PathBuf>)` (default: ignored), `skills(&Path) -> Vec<Skill>` (the skills for a project root; reads files, so the host calls it off the runtime; default none). `HarnessFuture<T>` is a boxed `Send` future.
- `SignIn { url, code: Option<CodeSubmitter>, done }`: `code` takes a code the page shows (`Arc<dyn Fn(String) -> HarnessFuture<Result<()>>>`), `done` resolves once signed in or failed. Dropping it ends the sign-in.
- `GenerateOptions { prompt, config }` (`config` fitted to the harness; its access is ignored); `Generation` is a boxed `Send` future of `Result<String, HarnessError>`: one answer with no tools, no thread and no session left behind.
- `StartOptions { session_id, thread_id, cwd, add_dirs, resume, config }`; `add_dirs` are other folders the agent may use without asking (the host passes `attachments_dir`); `config` is a `RunConfig` (model, effort, fast mode, access) already fitted to the harness. `resume` is the harness's own session ID of an earlier session (from `SessionInfo`), to continue it.
- `HarnessSession { input: Sender<HarnessInput>, output: Receiver<HarnessOutput> }` is the host's end; `SessionIo` is the adapter's. `HarnessSession::pair()` makes both, with bounded channels (16 in, 256 out).
- `HarnessInput`: `UserMessage(Vec<ContentBlock>)`, `ResolveApproval { approval_id, decision, answers }`, `Interrupt`, `SetAccess(Access)` (applies to the live session, turn or not; only levels the harness offers), `Stop`. `Stop` ends the session with `Exited(Stopped)`. Dropping `input` also ends it, without an `Exited`.
- `HarnessOutput`:
  - `Event(ThreadEvent)`: finished protocol events. The adapter makes the `TurnId`s and `ItemId`s, including the user's message item at the start of a turn. Never `SessionStarted` / `SessionEnded`, which belong to the host. The host only numbers, stores and broadcasts these events, so local and relayed clients see exactly what the harness produced.
  - Context: a harness reports how full its context window is as `Event(ContextUpdated)` whenever it changes (usually per model call); the host stores it like any event. A harness that can't tell sends none, and clients show nothing.
  - `Delta(ThreadDelta)`: streaming text and tool output for an in-progress item.
  - `SessionInfo { harness_session_id, model }`: `None` fields are unchanged.
  - `Exited(EndReason)`: the last output of a session.
- `HarnessError`: `NotInstalled(name)`, `Spawn { name, source }`, `Generate { name, message }`, `Unsupported { name, what }`, `Failed(message)` (a message for the user, as it is), `InvalidCode(message)`.

`FakeHarness` (id `fake`, name `Fake`, no models, access `Supervised` and `FullAccess`), for tests, and registered by the app in debug builds. Its CLI: version `FakeHarness::VERSION` (0.0.0) until `update` makes it `LATEST_VERSION` (0.0.1, what `latest_version` answers); signed in as `EMAIL` on `PLAN` until `sign_out`; `sign_in` shows `SIGN_IN_URL` and takes a code (a blank one is `InvalidCode`), which signs it in and finishes. A session started with a `config.model` reports it as `SessionInfo` first. Each `UserMessage` plays one turn:

1. `TurnStarted`
2. the user's message as `ItemCompleted`
3. an assistant message: `ItemStarted`, one `Text` delta per word, then `ItemCompleted`
4. `ContextUpdated`: `FakeHarness::CONTEXT_PER_TURN` (18k) more tokens per turn of the session, of a `CONTEXT_WINDOW` of 200k
5. `TurnCompleted` (`Completed`, 1 input and 1 output token)

The reply is `FakeHarness::DEFAULT_REPLY` ("Done.") or the text given to `with_reply`. `.holding()` keeps each turn open after the reply until `Interrupt`, which completes the message as `Interrupted` and the turn as `Interrupted`. Otherwise it ignores `Interrupt`. `.asking()` adds a `Bash` tool call (`FakeHarness::COMMAND`) before the reply and asks to approve it, waiting for the answer: allow completes the tool, deny fails it (output `FakeHarness::DENIED`) and the reply still follows, allow for the session also stops asking for the rest of the session, it doesn't ask while its access (from the config, then `SetAccess`) is `FullAccess`, and `Interrupt` resolves it as `Deny`, marks the tool `Interrupted` and ends the turn `Interrupted` (like Claude Code). Other `ResolveApproval`s are ignored. `Stop` exits as `Stopped`, unless `.ignoring_stop()`, which only ends when `input` is dropped (for the stop grace). `generate` answers `FakeHarness::DEFAULT_GENERATED` ("Generated text"), or the text given to `.generating(text)`, whatever the prompt. `.with_skills(skills)` sets `info().skills` and what `skills` lists, whatever the root.

### Claude Code

`ClaudeCode` (id `claude_code`, name `ClaudeCode::NAME` = "Claude Code") runs one long-lived `claude -p` per session, speaking `stream-json` on stdin and stdout.

- `ClaudeCode::new(path: Option<&Path>)`: resolves `path` (or `claude` on `PATH`) with `which`; `info().available` is whether that worked, and `info().status.path` the binary. The version is read from `claude --version` (its first word that starts with a digit and has a dot) on a background thread, so `info().version` is `None` until it answers. All of this is `harness/cli.rs`'s `Binary` (shared with Codex: the path asked for, the binary found, the version; `locate` for `check`, `set_path`). The app passes its entry in the device setting `harness_paths` at startup and `Host::set_harness_path` when it changes. `.without_update_check()` makes `latest_version` answer `None` (tests).
- The CLI (`claude_code/cli.rs`). Every command runs without `CLAUDECODE` in its environment (set when Kune itself runs inside Claude Code), with `kill_on_drop` and `CREATE_NO_WINDOW`. A failure's message is the last 4 non-blank lines it printed (stderr, else stdout; ANSI codes stripped), else its exit status.
  - `check`: looks for the binary again (again if `set_path` changed it meanwhile); none means no account, and for a set path, the error "… wasn't found.". Then `claude --version` and `claude auth status --json` together (15 s each). The status JSON (from its first `{`; signed out it may exit non-zero but still print it) becomes the `HarnessAccount`: `loggedIn`, `email`, `subscriptionType` with `planTier` as the plan ("max" + "max_5x" is "Max 5×", else capitalized), `orgName` unless it's "<email>'s Organization", and the method: `apiProvider` other than `firstParty` (`bedrock` "Amazon Bedrock", `vertex` "Google Vertex AI", `foundry` "Microsoft Foundry"), else `authMethod` (`claude.ai` "Claude account", `console` "Anthropic Console", `api_key` "API key"). Unreadable is an error.
  - `latest_version`: `GET https://downloads.claude.ai/claude-code-releases/<channel>` (plain text; 10 s, `ureq` with rustls on `ring`), where the channel is `autoUpdatesChannel` in Claude's `settings.json` (`$CLAUDE_CONFIG_DIR` or `~/.claude`): `stable`, else `latest`. The channel `claude update` follows, so "update available" agrees with it.
  - `sign_in`: `claude auth login` with stdin piped. As in a terminal, the CLI opens the browser on a page that hands the login back to its own localhost listener. It waits (30 s) for the first whole `https://` URL printed (one followed by whitespace) and returns it with a code submitter (the page shows a code when the browser didn't open). A code must be `code#state` (else `InvalidCode`, "That isn't the whole code…"); it's written to stdin, and "Invalid code" printed within 300 ms after is `InvalidCode` too. `done` waits for the process (10 min): success is signed in, else the last lines printed after "Paste code here if prompted".
  - `sign_out`: `claude auth logout` (15 s). `update`: `claude update` (10 min), which goes through the package manager when one installed it.
  - `set_path`: resolves the new path at once and forgets the version.
- Skills (`claude_code/skills.rs`): what Claude Code offers as `/name`, the user's (its config folder: `CLAUDE_CONFIG_DIR`, else `~/.claude`) then the project's (`.claude` in the root), the first of a name winning, as Claude Code picks; sorted by name. In each, `skills/<dir>/SKILL.md` then the older custom commands, `commands/<name>.md` (top level only; no plugins yet). The frontmatter (`key: value` lines, quoted or not, `>` / `|` blocks joined with spaces) gives `name` (else the folder or file name; no whitespace or slashes) and `description` (else the body's first line that isn't a heading); `user-invocable: false` leaves it out.
- Access (`claude_code/models.rs`): `Supervised` → `--permission-mode manual` (Claude reports it as `default`), `AcceptEdits` → `acceptEdits`, `Auto` → `auto` (Claude's classifier), `FullAccess` → `bypassPermissions`; `plan` and `dontAsk` aren't offered. The mode is always passed, so a user's own default can't skip Kune's approvals. `SetAccess` sends a `set_permission_mode` control request (its reply, and the `system status` line after it, are ignored).
- Models (`claude_code/models.rs`): a curated list by full ID, the default (`claude-opus-5-5`, Opus 5.5) first, then newest to oldest per family: Fable 5.2, Sonnet 5.5, Haiku 5.5, Fable 5.1, Opus 5, Sonnet 5, Haiku 4.5. Each has a label and a one-line description; all but Haiku 4.5 take efforts `low` … `max`, and the Opus models take fast mode.
- `start`: `NotInstalled` without a binary, `Spawn` if it won't start. Flags: `-p --input-format stream-json --output-format stream-json --verbose --include-partial-messages --permission-prompts host --permission-prompt-tool stdio --allow-dangerously-skip-permissions` (the undocumented `--permission-prompt-tool stdio` makes approvals arrive as `can_use_tool` control requests; the last only lets the session switch to `bypassPermissions` later), then `--session-id <kune session id>` for a new session or `--resume <harness_session_id>`, then the config: `--permission-mode <mode>` (always), `--model <id>`, `--effort <level>`, and fast mode as inline `--settings {"fastMode":true}` (layered over the user's own settings), each left out while unset. Then `--add-dir <dir>` for each of `add_dirs` that exists, so Claude reads attachments without asking. It runs in the thread's `cwd` with `kill_on_drop`, and `CREATE_NO_WINDOW` on Windows. The session ID is reported as `SessionInfo` before anything else.
- `generate` (`generate.rs`): `NotInstalled` without a binary. Runs `claude -p --output-format json --tools "" --strict-mcp-config --no-session-persistence --system-prompt <short-text prompt>` plus `--model` / `--effort` from the config (never fast mode), in the temp folder (so no project's `CLAUDE.md` comes along), with the prompt on stdin, `kill_on_drop` and `CREATE_NO_WINDOW`. The answer is the JSON's `result`, trimmed. `is_error`, a failed exit (with the last stderr line, or the result's message), unreadable output, or no answer within 25 s (under the client's 30 s request timeout) is `Generate`.
- `process.rs`: feeds inputs to the parser and writes what it returns to stdin; parses each stdout line. `Stop` or a dropped `input` closes stdin, passes on what Claude still prints, and kills it after 2 s (inside the host's own `stop_grace`): `Exited(Stopped)`. Claude exiting by itself is `Completed` on success, otherwise `Crashed { code, message }` with the last 20 stderr lines. If the host stops listening, the task ends and the child is killed.
- `wire.rs`: the stream-json lines Kune reads (unknown types and fields are ignored) and the lines it writes: user messages (images first, as base64 image blocks: `Image` blocks, and `Attachment`s of kind `Image` read from disk when at most 3.75 MiB, 5 MB as base64, the API's limit; then the text as one block, as typed: text, file refs as `@path` and skills as `/name` inline, back-to-back texts on their own lines, since Claude Code only runs a `/name` that starts the text; then, if there are attachments, a text block listing each one's path, "(image, shown above)" after the inlined ones, so Claude can open the rest or reuse any), `interrupt` control requests, control responses.
- `parser.rs` (no I/O): a user message starts a turn (`TurnStarted`, the user's `ItemCompleted`); `system init` reports the harness session ID and model when they change; streamed text blocks become in-progress items fed by `Text` deltas, completed by the final `assistant` line; a thinking block only gets its `Reasoning` item with its first text, so an empty one (newer models omit their thinking, as in every recording) leaves no item; tool uses become `ToolCall` items (`tool_kind`, a one-line `tool_title`) completed or `Failed` by their `tool_result`; an API error reply becomes an `Error` item; compaction: `system status` `compacting` starts an in-progress `Compaction` item (one of the turn's open items, so a compaction that never ends fails with its turn), `system compact_boundary` completes it with its `compact_metadata` (`trigger`, `pre_tokens`, `post_tokens` as `tokens_after`, also reported as the context since `/compact` makes no call after it; `post_tokens` leaves out the system prompt and tools), and the next `message_start` completes it again with the measured prompt as `tokens_after`; other `status` lines are ignored. `can_use_tool` becomes an `ApprovalRequested` (allow keeps the input; allow-for-session applies Claude's suggestions for the session only: its `addRules` when it has them, else the rest, which is `setMode` to `acceptEdits` for an edit or `addDirectories` for a path outside the project; deny); a `can_use_tool` for `AskUserQuestion` (Claude asks for it in every mode, bypass included) becomes an approval with its `questions` (`ToolKind::Question`, titled by the first question; with none readable it is denied at once): answering allows it with the input plus `answers` keyed by question text (several picks joined with ", ", unanswered ones left out), also put on the call's item input so the timeline can show them, skipping denies it ("The user skipped these questions."); a cancelled request is resolved as `Deny`; other control requests get an error reply. `Interrupt` sends an `interrupt` control request, and the `result` then ends the turn as `Interrupted` even if Claude emits a final assistant message and reports success. `result` ends the turn: leftover open items `Interrupted` or `Failed`, pending approvals denied, usage and this turn's share of the session's cumulative cost. Context: each API call's `message_start` reports its prompt (input + cache read + cache write tokens) as `ContextUpdated`; its `message_delta` adds the answer's output, reported at the turn's `result` together with the window, `contextWindow` from `model_usage_since_last_result` (the session model's, else the largest). So the first calls of a new process have no window, and the reducer keeps the last one. Nothing is reported twice in a row. Subagent lines (`parent_tool_use_id`) are skipped.

### Codex

`Codex` (id `codex`, name `Codex::NAME` = "Codex") is OpenAI's Codex CLI, through `codex app-server`: JSON-RPC (one JSON object per line, without the `"jsonrpc"` field) over stdio. So far only the CLI itself; `start` and `generate` answer `Unsupported` ("Codex can't run threads yet from Kune"), or `NotInstalled`. No models, access levels or skills yet.

- `Codex::new(path: Option<&Path>)`: like `ClaudeCode::new`, with `codex` (a shared `Binary`). `codex --version` prints `codex-cli 0.177.4`.
- The CLI (`codex/cli.rs`): every command runs with `kill_on_drop` and `CREATE_NO_WINDOW`.
  - `request(binary, method, params)`: one request on an app-server of its own (15 s for all of it): `initialize` (`initialize_params()`: `clientInfo` `kune` / "Kune" / the crate version, `experimentalApi`), waiting for its reply, then `initialized` and the request; notifications are skipped, server requests refused with `-32601` (a request left unanswered hangs the server), and it's killed once the reply is in. A JSON-RPC error is its `message`; the server closing first is the last lines of its stderr (kept as an 8 KiB tail, since it logs at INFO whatever `RUST_LOG` says).
  - `check`: `Binary::locate`, then `codex --version` and `account/read` (`refreshToken: false`) together. The account: `null` is signed out unless `requiresOpenaiAuth` is false (a provider that needs no sign-in); `chatgpt` is "ChatGPT account" with its `email`, `planType` as the plan ("Pro Lite" for `prolite`, …, else capitalized with spaces; `unknown` none) and `workspaceName` as the organization; `apiKey` "API key"; `amazonBedrock` "Amazon Bedrock"; `gcp` "Google Cloud". Unreadable, or a failed request, is an error.
  - No `latest_version`, `sign_in`, `sign_out` or `update` yet (`Unsupported`).

## Store

`Store` is the host's SQLite database (`rusqlite`, bundled), at `HostConfig::db_path`. It blocks, so the host only uses it through `Shared::with`.

- Rows are the protocol types stored as JSON blobs: `json TEXT NOT NULL CHECK (json_valid(json))`, in `STRICT` tables. A real column exists only for something SQL has to work with (keys, foreign keys, ordering), never just to mirror a field. So adding a field to a protocol type needs no migration, as long as it's `#[serde(default)]` or `Option`.
- `Store::open(path)` / `open_in_memory()` turn on WAL, `synchronous = NORMAL`, `foreign_keys` and a 5 s busy timeout, then migrate.
- Migrations are the SQL strings in `store/migrations.rs`. `PRAGMA user_version` counts how many have run. Each one runs in its own transaction together with its version bump, so a failed migration leaves the schema at the last good version. A database newer than the build fails with `StoreError::TooNew`. Only ever append; never edit a migration that has shipped.
- Projects: `projects()` returns them in insertion order, `project(id) -> Option`, `put_project` upserts by ID (a replaced project keeps its place in the order), and `delete_project(id) -> bool` returns whether the project existed.
- Threads: `threads()` returns them in insertion order, `thread(id) -> Option`, and `put_thread` upserts by ID. The `threads` table has a real `project_id` column for its foreign key, which cascades on project delete, so a thread can't be stored without its project.
- Thread events: `append_thread_event(thread_id, seq, event)` (the `(thread_id, seq)` key refuses a seq stored twice; the thread must exist), `thread_events(thread_id, after) -> Vec<(Seq, ThreadEvent)>` in order, and `thread_state(thread_id)`, which replays them into a `ThreadState` and fails with `StoreError::Gap` if a seq is missing.
- `checkpoint()` folds the WAL into the database file (`TRUNCATE`). Dropping the store closes it.
- `StoreError`: `Sqlite`, `Json` (a stored row doesn't deserialize), `TooNew { found, supported }`, `Gap { thread_id, gap }`.

Schema: v1 `projects`; v2 `threads` (+ index on `project_id`); v3 `thread_events` (`thread_id` cascading with its thread, `seq`, `json`; primary key `(thread_id, seq)`, `WITHOUT ROWID`).

## Modules

| Module | Contents |
| --- | --- |
| `config` | `HostConfig` |
| `host` | `Host`: `start`, `connect`, `shutdown` |
| `connection` | `Connection`, the handshake, the task serving each client, and thread stream forwarding |
| `shared` | `Core`, `Shared`: store + `HostState` + event broadcast + harnesses + thread owners behind one lock |
| `thread` | the thread owner, `ThreadHandle`, `ThreadCommand`, `Subscription` |
| `commands` | `handle(command)` |
| `git` | `run`, `toplevel` |
| `providers` | `RefreshHarnesses`, sign-in and out, updates: the harness statuses and the sign-in in progress |
| `project_icon` | `find`: a project's icon file |
| `attachments` | `store`, `read`, `exists`: uploaded attachments on disk; `file_name`, `media_type` |
| `harness` | `Harness`, `StartOptions`, `HarnessSession` / `SessionIo`, `HarnessInput` / `HarnessOutput`, `HarnessCheck`, `SignIn`, `HarnessError`; `harness/fake.rs`: `FakeHarness`; `harness/claude_code.rs`: `ClaudeCode`, with `cli.rs` (finding the binary, its version, account, sign-in and out, updates, the latest release), `generate.rs` (one-off text), `models.rs` (the catalog and its flags), `process.rs` (the child process), `wire.rs` (stream-json lines) and `parser.rs` (lines to events); `harness/codex.rs`: `Codex`, with `cli.rs` (its version, account, and one-off app-server requests); `harness/cli.rs`: `Binary` and helpers both CLIs share (`parse_version`, `last_lines`, `strip_ansi`, `CREATE_NO_WINDOW`) |
| `error` | `HostError` and its mapping to `ProtocolError` |
| `store` | `Store`, `StoreError`; `store/migrations.rs` holds the schema |

## Connections

1. The first message must be `Hello`. Anything else gets `Rejected` (`InvalidRequest`) and the connection closes; an incompatible major version gets `Rejected` (`VersionMismatch`, from `ProtocolVersion::check`). Otherwise the host answers `Welcome` with `ProtocolVersion::CURRENT`, the identity's ID and name, and the crate version.
2. Each `Request` runs in its own task, so a slow one (git) doesn't hold up the connection. Its `Response` and the events it causes can arrive in either order.
3. `Subscribe { stream: Host }` sends a `HostSnapshot`, then forwards every `HostEvent`. Subscribing again sends a new snapshot and replaces the old subscription. If the connection falls more than 256 events behind, it sends a fresh snapshot instead of the missed events. `Unsubscribe { stream: Host }` stops the events.
4. `Subscribe { stream: Thread, since }` starts a forwarding task for the thread, replacing any earlier one; `Unsubscribe` aborts it, and so does the connection closing. The task asks the owner to subscribe. The owner, between two events, makes a live receiver and the start of the stream:
   - `since: Some(n)` with `n` at or below the thread's seq, and no item still streaming: the stored events after `n`, as `ThreadEvent`s.
   - Otherwise (`None`, `n` ahead of the host, an item mid-stream whose deltas weren't stored, or the store failing): a `ThreadSnapshot`.

   Then everything live: events and deltas. Falling more than 1024 messages behind gets a fresh snapshot. An unknown thread gets nothing, and a removed thread's stream just ends.
5. `Ping` gets `Pong`. A second `Hello` and `Unknown` are ignored.

The task ends when the client drops its `tx` or the host stops.

## Tests

`tests/host.rs` drives a real `Host` (on a temp dir) through `Connection`s (helpers in `tests/common`):

- the handshake and both rejections; pings; an unknown request answering `Unsupported`
- the empty first snapshot
- `CreateProject` from a subdirectory getting the repo root and the folder name, reaching every subscriber, and showing up in a later subscriber's snapshot
- a trimmed custom name
- a folder outside a repo becoming its own root, and so does a folder nested inside it
- refusing a missing path, a relative path, a second project in the same repo, and the same plain folder twice
- `RemoveProject`, then `NotFound` for a removed or unknown project
- `GetProjectIcon`: none, then a favicon added since; `NotFound` for an unknown project
- `CreateThread`: the defaults, trimmed and blank titles, reaching every subscriber; refusing an unknown project and `worktree: true`
- a new thread's stream starting with an empty snapshot, and an unknown thread's getting nothing
- `RenameThread` / `ArchiveThread`: the update event, no-ops sending nothing, an empty title, unknown threads
- removing a project removing its threads, also after a restart
- `Unsubscribe` stopping events
- projects and threads surviving a restart
- shutdown closing connections

`tests/approvals.rs`, with an asking `FakeHarness`:

- an approval: the status going `Running`, `AwaitingApproval`, then back; the approval pointing at its tool call; two clients answering at once with exactly one getting through; allowing completing the tool; answering a resolved approval being `NotFound`
- denying failing the tool (the turn still completes), allowing for the session, and the next turn not asking
- access changes reaching the running session without a restart: full access not asking, supervised asking again
- interrupting a pending approval (denied, tool and turn `Interrupted`, `Idle`); stopping the session with one pending (dropped, `Idle`, answering it `NotFound`)

`tests/threads.rs`, with the `FakeHarness`:

- a message starting a session and streaming the turn (event order, seq, items, context), the status going `Running` then `Idle`, and the session staying up for a second turn
- `SetThreadConfig` storing the config, and the next message restarting the session (the old one `Stopped`) on the new model
- a later subscriber getting the same state as a snapshot; resubscribing `since` a seq getting just the newer events; `since` ahead of the host getting a snapshot
- events surviving a restart, the open session ended as `Stopped`, and the next message starting a new session
- a restart mid-turn leaving the thread `Idle` and the turn's message `Interrupted`
- a running turn refusing a second message (also before its `TurnStarted`) and being interrupted; `Interrupt` with no turn refused
- `StopThread` ending the session, being a no-op without one, and the next message starting a new session
- `StopThread` mid-turn replying only once the session has ended (thread `Idle`, turn's message `Interrupted`)
- a session ignoring `Stop` dropped after the grace, with a second `StopThread` waiting for the same end
- archiving a thread stopping its session
- refusals: an unknown thread, empty content, an unknown approval, an unregistered harness
- `ListHarnesses`
- `GenerateText`: the fake's answer; a blank prompt and an unregistered harness refused
- `ListSkills`: the fake's skills; an unknown project and an unregistered harness `NotFound`
- removing the project stopping its running thread

`tests/providers.rs`, with the `FakeHarness`:

- `RefreshHarnesses` going `Checking` then checked (account, latest version, an update available), a later subscriber's snapshot having the same, and refreshing one harness
- signing out (`SigningOut`, then signed out), then in: the page with `takes_code`, a blank code refused, a code finishing it signed in
- a cancelled sign-in ending (no error, a late code refused) and another starting after it
- a sign-in in progress refusing sign-out and update ("Fake is signing in"), and a refresh skipping it
- updating (`Updating`, then the latest version and no update available)
- every command refusing an unknown harness

`tests/attachments.rs`: an upload of an image and a file (kind, name, media type, under `attachments/`), reading the image back, and sending both with text (the user message keeps them); reading a file outside the attachments and sending one as an attachment both refused.

Unit tests:

- `store`: migrating once and reopening, rejecting a newer schema, a failed migration rolling back to the last good version, project upsert / order / lookup / delete, thread upsert / lookup, a thread needing its project, project delete cascading to threads, thread events in order / after a seq / refusing a duplicate seq / needing their thread / going with it, `thread_state` replaying and refusing a gap, the `json_valid` check, unreadable rows coming back as `Json` errors, `checkpoint` truncating the WAL.
- `git`: `toplevel` from a subdirectory (native separators), failing outside a repo.
- `project_icon`: name ranking, nothing found (other icons don't count), name before format before folder, monorepo packages, skipping empty and oversized files.
- `attachments`: storing under the original name in a folder of its own, reading back only what's inside the folder (not `..`, not the folder itself), refusing bad base64 and oversized uploads, safe names, media types trusting the bytes for images.
- `harness::claude_code::wire`: attachments as an image block first and a list of paths after the text; an unreadable image only listed.
- `harness::fake`: two turns through the session interface reducing into a `ThreadState` (items, deltas, usage); a holding turn waiting for `Interrupt`; `Stop` exiting as `Stopped`; dropping `input` ending the session; `info`.
- `harness::cli`: versions (`codex-cli 0.177.4` too), the last lines of output.
- `harness::codex`: a missing binary being unavailable and `NotInstalled`; `cli`: the account from `account/read` (ChatGPT with plan and workspace, API key, signed out, a provider needing no sign-in, unreadable). Ignored: the real CLI's version and account (`cargo test -p host --lib codex -- --ignored`).
- `harness::claude_code`: a missing binary being unavailable and `NotInstalled`; `models`: the config becoming flags, only Opus offering fast mode; `cli`: the account from `auth status` (plan and method labels, a personal organization left out, text before the JSON, unreadable output), a sign-in URL only once whole (ANSI codes stripped). Ignored: the real CLI's version and account, and the latest release from Anthropic's servers (`cargo test -p host --lib -- --ignored`).
- `harness::claude_code::parser`: replays the recordings in `tests/fixtures/claude_code` (`<name>.jsonl` is Claude's stdout, `<name>.stdin.jsonl` what Kune wrote), playing Kune's side and checking every line it writes against the recording: plain answers, tool calls (one failing), approvals (allow, deny, allow for session), an interrupt, an interrupt with an approval pending, an API error, a resumed session's cost (the recorded thinking is empty, so none has a reasoning item); plus a synthetic stream: thinking with text getting an item, empty thinking getting none, and a cut-off message ending `Interrupted`; plus the context after each API call of `tool_call` and at each turn's end (with the window); plus which suggestions allow-for-session keeps; plus skipping unreadable lines, refusing other control requests, questions (the approval they become, answers in `updatedInput.answers`, skipping), and tool kinds and titles.

`tests/claude_code.rs` has `harness = false`: its binary is also the fake `claude`. Started with `--version` it prints `9.9.9 (Claude Code)`; started with Claude's flags it logs them to `args` in its working directory and acts on the `behavior` file there (replay the `turnN.jsonl` files one per stdin line, exit, crash, hang, or read stdin to the end, logging it). So it runs on every platform. It covers a session replaying `plain` and stopping on request (flags, session ID, stdin lines), a resumed session's `--resume`, `--permission-mode`, `--model` and `--effort`, `SetAccess` writing `set_permission_mode` requests to a live session, the version and exiting `Completed` or `Crashed` with stderr, killing a session that ignores stdin, `ListHarnesses` reporting Claude Code with its version, a thread saving Claude's session ID (in its first `SessionStarted`, straight before `TurnStarted`) and resuming it after a restart (both runs on the default model and effort, with `--add-dir` for the attachments), and the `approval` recording played through a thread (allow, deny, allow for session) with what Kune writes to Claude's stdin matching the recording line for line (the fake pauses after each `control_request` for the answer). Started with `auth` or `update`, the fake is the CLI: `auth status` prints a signed-in account, `auth login` shows a page and takes `good#code` (answering anything else "Invalid code"), `auth logout` and `update` succeed; a test checks the account, version and path, a sign-in refusing bad codes and finishing with the good one, signing out, updating, and a `set_path` to a missing binary. `cargo test -p host --test claude_code -- --ignored` runs one turn against the real CLI (costs a few tokens).

Tests need `git` on `PATH`.

## Dependencies

[`protocol`](protocol.md), [`identity`](identity.md), `base64`, `rusqlite` (`bundled`), `serde`, `serde_json`, `tokio` (`rt-multi-thread`, `sync`, `macros`, `process`, `io-util`, `time`), `tracing`, `thiserror`, `which` (finding `claude`), `ureq` and `rustls` (`ring`, not aws-lc-rs, which needs CMake and NASM to build on Windows; the latest Claude Code release). Dev: `tempfile`, `tokio` (`time`).
