# host

Owns projects, threads and their harness sessions, and serves [`protocol`](protocol.md) clients. No GPUI. It runs on its own thread and tokio runtime so it can move into a daemon unchanged. Clients, the in-process app included, only talk to it in protocol messages over a `Connection`; what isn't a command (harness paths, worktree settings, the identity) can't be reached remotely. Flows that cross crates are in [architecture](../architecture.md).

## Map

Paths are under `crates/host/src`.

### Host and connections

- `lib.rs`: the public API, all re-exports.
- `config.rs`: `HostConfig`, everything the host needs from outside. The app fills it in `crates/kune/src/local_host.rs`; the host never reads the `settings` crate.
- `host.rs`: `Host`: `start`, `connect`, `connect_as`, `stop_threads_for_update`, `shutdown`, and the app's live settings: `set_harness_path`, `set_worktrees`, `set_harnesses_off`, `set_auto_compact`, `set_compact_idle`, `set_shell`, `set_computer_use`.
- `connection.rs`: `Connection` (the client's pair of channels), `serve` (handshake, requests, subscriptions), `subscribe_host`, `forward_thread`, `watch_files`.
- `policy.rs`: `Caller` (`Local` or `Remote`) and `check`, what each may do.
- `commands.rs`: `handle`, one match over every `Command`. Project, thread and folder commands are done here (`create_project`, `create_thread` with its `NewThread` and `Checkout`, `fork_source`, `update_thread`, `sync_access`, `browse_folders`, `list_skills`, `generate_text`); the rest goes to the modules below or, through `thread_command`, to the thread's owner.
- `error.rs`: `HostError`, its `code()`, and `From<HostError> for ProtocolError`, the only place host errors cross into the protocol.

### State and threads

- `shared.rs`: `Core` (store, `HostState`, event broadcast, harnesses and their statuses, thread owners, warm sessions, settings, MCP server) and `Shared`, the lock around it. `Core::load`, `emit`, `subscribe`, `snapshot`, `owner`, `setup` (a thread's harness and fitted config), `inherited` (the threads it continues), `new_session`, `set_thread_status`, `update_status`.
- `store.rs`: `Store`, the SQLite database, and `StoreError`. `store/migrations.rs`: `MIGRATIONS`.
- `thread.rs`: the thread's owner. `ThreadHandle` is what others hold, `ThreadCommand` what it's told, `Owner` the task: `run` (its loop), `command`, `send_message`, `start_session`, `hand_off`, `conversation`, `conversation_lost`, `clear_goal`, `on_output`, `emit`, `stop`, `end_session`, `end_unused_session`. Kune's own questions: `Ask`, `show_ask`, `answer_ask`, `provide_secret`.
- `handoff.rs`: what an agent is told of a conversation it wasn't there for: `missed` finds it, `tell` writes it. `Inherited` is the threads a thread continues, as `Part`s.
- `warm.rs`: starting sessions. `LaunchSpec::launch`, `take_or_launch`, and `Pool`, the ones started early by `prepare` and `prepare_new`.
- `subagent.rs`: `cut_output`.

### Folders and files

- `terminals.rs`: `Terminals`, the shells open in terminals; `Log`, the output kept for reconnecting; `Shell`, the one to run, and `command`, how each is started and its environment.
- `shell_folder.rs`: `ShellFolder`, which folder a shell is in; `report`, what makes shells on Windows tell.
- `files.rs`: `root` (a `FileRoot` to its folder), the file commands (`list`, `read`, `write`, `committed`, `changes`, `search`, `find`, `create`, `rename`, `trash`), and `Watch` for the files stream.
- `branches.rs`: `list`, `switch` (also creates), and `HeadWatch` for the git stream. It watches `HEAD.lock` too: a commit doesn't change HEAD itself.
- `checkpoints.rs`: `Checkpoints`, a thread's files before and after each turn; `changes` and `file`, what differs between the start of one turn and the end of the same or a later one; `remove`, for a removed project's.
- `changes.rs`: what differs from a `ChangesScope`: `list` the files, `file` one's text before and now. The scopes with turns go to `checkpoints.rs`, the others compare the working files with a commit. `of_turn` answers `GetTurnChanges`.
- `history.rs`: a repository's `repository`, `commits`, `details` of one, and a `file` before and after it, each with its limit. A folder that's in no repository is no error for `repository`.
- `worktrees.rs`: `WorktreeConfig`, `WorktreeLocation`; `create`, `undo`, `ensure`, `remove_archived`, `remove_all`, `rename`.
- `attachments.rs`: files in `attachments_dir`: `store` (an upload), `keep` (bytes the host has), `read`, `exists`, `media_type`.
- `images.rs`: `show` (for `show_image`), `keep_generated`, `linked` (an image in an agent's markdown, not copied), and the checks they share.
- `secrets.rs`: `Secrets`, the values users give agents: for one session (`store`, a `SecretFile`) or the project's own (`save`, `saved_path`, `remove`). `note` is what an agent is told of the ones a message mentions. The `private` module limits the folders to this user, per OS.
- `recent_folders.rs`: `list` and `merge`, folders the agents were used in, as projects to add.
- `project_icon.rs`: `find`, ranked by `NAMES`, then format, then `DIRS`; `check` for a chosen one, which is in the store and wins (`Project::custom_icon`).

### Agents

- `providers.rs`: each harness's CLI for the settings page: `load`, `refresh`, `sign_in`, `submit_code`, `cancel_sign_in`, `sign_out`, `update`.
- `usage.rs`: how much of each harness's limits is gone, and whether it will last: `watch`, `due`, `refresh`, `record`, `forecast`, `forget`.
- `mcp_backend.rs`: `McpBackend`, the host's side of the [`mcp`](mcp.md) tools.
- `computer.rs`: `Computer`, what each thread's agent does in this device's apps through [`computer_use`](computer_use.md): its cursor, whether the user lets it, and stopping it. `Hands` is one tool call's use of it.
- `harness.rs`: the interface to an agent: `Harness`, `StartOptions`, `HarnessSession` and `SessionIo` (the two ends of a session's channels), `HarnessInput`, `HarnessOutput`, `SignIn`, `AutoCompact`, `HarnessError`.
- `harness/process.rs`: `Process` runs a session's child process and drives a `Protocol`, the adapter's I/O-free parser, whose methods return `Actions` (outputs for the host, lines for stdin, a crash, marks, a `Lookup`). A `Lookup` is how a parser gets something read from elsewhere without doing I/O: `Process` runs it beside the session and hands what it found to `Protocol::looked_up`.
- `harness/cli.rs`: shared by the CLIs: `Binary` (path asked for, path found, version; `find_quickly` looks on `PATH`, then in `install_dirs`; `find` then asks the login shell), `command` (starts a CLI, with the login shell's `PATH`), `http_get`, `sign_in_page`, `signed_in`, `complaint` (the error worth showing in what a command printed).
- `harness/shell_path.rs`: the login shell's `PATH`: `get` (read once), `refresh`. Nothing on Windows.
- `harness/recent.rs`: reading the CLIs' session logs, for each one's own `recent.rs`.
- `harness/questions.rs`: `answer_map`. `harness/suggestion.rs`: `clean`. `harness/timing.rs`: `Timing`, which logs where a session's time goes from the `Mark`s.
- `harness/fake.rs`: `FakeHarness`, scripted, for tests and debug builds.

### Claude Code: `harness/claude_code.rs`, `harness/claude_code/`

- `claude_code.rs`: `ClaudeCode`, the fixed flags (`ARGS`), `start`, and `mcp_config`.
- `cli.rs`: one-off commands: `version`, `account`, `sign_in`, `sign_out`, `update`, `latest_version`, `config_dir`.
- `models.rs`: the curated `catalog`, access levels and their `permission_mode`, and `config_args` (a `RunConfig` as flags).
- `generate.rs`: `run`, one-off text with no tools and nothing saved.
- `skills.rs`: `find` reads skills and custom commands from disk.
- `usage.rs`: `read` asks a `claude` of its own for the account's limits.
- `wire.rs`: the stream-json lines read (`Line`, `System`, `StreamEvent`, `UserBlock`, `ResultLine`, `ControlRequest`) and written (`user_message`, `interrupt`, `stop_task`, `rewind`, `set_permission_mode`, `control_success`).
- `parser.rs`: `Parser`, the session's state. `line` dispatches to `system`, `stream`, `assistant`, `user`, `result`, `control_request`. Tools: `tool_kind`, `tool_title`.
- `subagents.rs`: `Subagents`, by the tool use ID of the call that started each.
- `endpoint.rs`: `Endpoint`, another provider's models for Claude Code to run on: `info`, `refresh`, `context` (refuses less than `MIN_CONTEXT`), `env`. `ollama.rs`: the first of them: `url` (from `OLLAMA_HOST`), `served` (its models), `load` (loads a model and gives its context).
- `goal.rs`: what Claude says about a goal, read from its answers (`said`, `not_met`) and from the session's log (`verdict`, `active`, `Status`).

### Codex: `harness/codex.rs`, `harness/codex/`

- `codex.rs`: `Codex`: `start`, the model catalog and the skills cache.
- `cli.rs`: one-off commands, `Probe` (a short-lived app-server for a few requests), `starting` (the start lock), `initialize_params`.
- `models.rs`: `Catalog::parse` of `model/list`. `skills.rs`: `parse` of `skills/list`. `usage.rs`: `read`, the limits from `account/rateLimits/read`.
- `generate.rs`: `run`, one turn on an ephemeral thread of a `Probe`.
- `commands.rs`: `Command::parse`, the slash commands Kune runs for Codex.
- `wire.rs`: JSON-RPC lines, and `user_input`, a message as Codex takes it.
- `parser.rs`: `Parser`. Startup: `handshake`, `open_thread`, `thread_ready`. Turns: `send`, `steer`, `run`, `start_turn`, `interrupt`, `finish_turn`. Incoming: `line` dispatches to `reply`, `server_request` and `notification`; items to `item_started`, `item_completed`. Access: `approval_policy`, `sandbox_policy`, `set_access`.
- `parser/goal.rs`: `Pursued`, the goal of Codex's thread, and everything the parser does about it.
- `parser/subagents.rs`: `Child`, a subagent's own nested `Parser`; `Child::report` turns its outputs into the subagent's.
- `tools.rs`: `calls`, a Codex item as `ToolCall`s in Claude Code's shapes.
- `approvals.rs`: `request` (what's asked, and whether the access allows it outright), `response`, `cancel`.
- `questions.rs`: questions in agent messages: `asked`, `call`, `reply`.

### Grok: `harness/grok.rs`, `harness/grok/`

- `grok.rs`: `Grok`: `start`, the access levels (`ACCESS`), the model catalog and the plan, which only `usage` tells. `dir` is where it keeps its gate and the folder titles are written in.
- `cli.rs`: one-off commands: `version`, `account`, `models` (a short-lived agent without a session), `sign_in`, `sign_out`, `update`, `latest_version`.
- `gate.rs`: `write`, the plugin that makes Grok ask before every tool not in `UNGATED`.
- `models.rs`: `Catalog::parse` of the models, xAI's own only (`in_plan`); `offer`, what a session's model can be set to.
- `generate.rs`: `run`, one `grok -p` turn, whose session is deleted afterwards. `usage.rs`: `read`, from `grok usage --json`. `skills.rs`: `find`, from `grok inspect --json` in the project's folder. `recent.rs`: `find`, the folders Grok was used in.
- `wire.rs`: JSON-RPC lines, `sign_in_method`, and `prompt`, a message as Grok takes it.
- `parser.rs`: `Parser`. Startup: `handshake`, `open_session`, `session_open`, `configure`, `prepared`. Turns: `send_prompt`, `send_steers`, `steer_settled`, `interrupt`, `turn_completed`, `finish_turn`. Incoming: `line` dispatches to `reply`, `server_request` and `notification`; updates to `update` and `own_update`.
- `parser/subagents.rs`: subagents, each a Grok session of its own on the same connection.
- `tools.rs`: Grok's and Composer's tools in Claude Code's shapes. `approvals.rs`: `request`, `allowed`, `response`. `questions.rs`: `asked` and its answer.

## How it works

### A command

1. `connection::serve` takes the `Hello`, answers `Welcome` or `Rejected`, then loops over the client's messages and its streams.
2. Each `Request` runs in its own task, so a slow one doesn't hold up the rest. Replies and the events they cause come in any order.
3. `policy::check`, then `commands::handle`, then a `Response`. Internal errors are logged with their whole chain.
4. A change happens in one closure of `Shared::with`, under the lock: write to the store, then `Core::emit`, which applies the event to `HostState`, drops the owners and warm sessions of what's gone, and broadcasts it.

Streams end with the connection. A client that falls behind on the host stream (`subscribe_host`) or a thread's (`forward_thread`) gets a fresh snapshot instead of what it missed.

### A message

1. `commands::handle` checks its attachments, unarchives the thread, runs `worktrees::ensure`, and hands it to the thread's owner. `Core::owner` starts the owner on first use, from the events in the store.
2. `Owner::command` decides: a message it already has is answered as done; `steer` goes into the running turn as `HarnessInput::Steer`; any other is refused while a turn runs.
3. `Owner::send_message` looks up the thread's harness and fitted config (`Core::setup`), ends a session that needs a restart, and starts one if there's none (below). `hand_off` works out what the agent missed. Then a [checkpoint](#a-checkpoint), and `send_input(HarnessInput::UserMessage)`, with that as its `history`.
4. In the adapter, `Process::run` passes the input to `Protocol::input` and writes the lines it gives back to the CLI. Each line the CLI prints goes to `Protocol::line`.
5. The parser's outputs reach `Owner::on_output`. A `HarnessOutput::Event` goes to `Owner::emit`: flush held text, stamp and cut the item, number and store the event, apply it to the `ThreadState`, broadcast. A `Delta` is merged with those before it (`buffer_delta`) and broadcast by `flush`, never stored.
6. `sync_status` works out the thread's status; `Core::set_thread_status` stores it, sets `unread`, and sends `ThreadUpdated`.

### A session starting

`Owner::launch_spec` says what's wanted (harness, folder, config, the conversation to resume or copy) and `warm::take_or_launch` takes a waiting session that fits, or launches one: a token from the MCP server, then `Harness::start`. The owner records `SessionStarted`; anything the session already said goes into it or comes right after.

Agents take seconds to come up, so clients send `PrepareSession` while a message is being written. For an existing thread its owner does it (`Owner::prepare`), for a draft `warm::prepare_new`. These sessions live outside the thread's events until used, so an unused one leaves no trace. They're dropped by age and number, by `StopThread`, when the thread is archived or its project hidden or removed, and by a branch switch, since they've read the old branch.

### A handoff

A conversation belongs to one model (`Agent`: a harness and a model). Providers cache per model, so another one would pay to read all of it anew; it gets a session of its own and a handoff instead, within the same harness too. The model changes with `SetThreadConfig` or `SetThreadHarness`, and a thread can continue another from the end of one of its turns (`ForkThread`, `Thread::forked_from`). These only change or create the `Thread`; the work happens at the next message.

1. `Owner::conversation` picks the model's own conversation to go on with: its last one in this thread (`Session::is_with`), or, if nothing has been said here, a copy of the source's (`StartOptions::fork`). `Inherited::native` allows the copy only if the same model had the whole conversation, nothing came after the turn, and the folder is the same, as both CLIs file conversations by folder.
2. `Owner::hand_off` calls `handoff::missed`: everything after the last thing this conversation's agent made, plus what's inherited if it has nothing yet. So a model that comes back is told only what came since.
3. `handoff::tell` writes it out within a budget: the newest messages first, then the older ones and tool calls that fit, in order. Nothing is summed up by a model. Gaps name the `read_thread` call that reads them, if the agent has Kune's tools.
4. `emit_handoff` puts an `ItemKind::Handoff` in the timeline, and the text goes with the message as `HarnessInput::UserMessage::history`, never stored.

If the harness no longer has a conversation it was asked to resume (`HarnessOutput::Lost`), `conversation_lost` withdraws the turn and ends the session, and `resend` sends the same message to a new one, which is told everything.

### Stopping

`Interrupt` ends the turn and keeps the session. Before an update, `Host::stop_threads_for_update` ends every session without waiting for its harness, the working ones as `EndReason::Updated`, after storing what their unfinished items have so far. `Host::shutdown` closes the store too (`Shared::close_store`): the app outlives its host then, and may have to put a copy of the database back. `StopThread` ends the session: `Owner::stop` sends `HarnessInput::Stop` and answers once `end_session` has run. `Process` closes stdin, reads what's left and kills the child after a grace, which must stay shorter than `HostConfig::stop_grace`, when the owner drops the session.

A session with nothing to do for `HostConfig::idle_timeout` is ended too, since each holds an agent and all its MCP servers in memory; the next message or `PrepareSession` resumes its conversation. `Owner::unused_until` has the checks that are cheap enough for every round of the loop, and any command starts the wait anew. `end_unused_session` makes the rest once the time is up: nothing in progress, no idle compaction still to come, and no call of a tool that `Harness::leaves_waiting`. If the session has to stay, it's looked at again after another timeout.

`Host::shutdown` doesn't end sessions: the runtime drops their tasks and their threads' in any order. `Shared::close` comes first, so an owner that sees its session go (`Shared::is_closing`) stops without recording a crash, and `end_stale_sessions` ends the session at the next start.

When Windows shuts down or signs out, it can end the agents' processes before Kune is told to quit. They exit with `ENDED_BY_WINDOWS`, which `Process::exited` reports as `EndReason::Stopped`, not a crash.

`WithdrawMessage` takes back a steered message the agent hasn't read yet (`HarnessInput::Withdraw`). Nothing is reported: if it was too late, the message's item comes as usual. Claude Code and Grok have such messages; Codex takes a steer at once.

With `take_back`, a turn interrupted before the agent answered is undone: `Owner::withdraw` records `TurnWithdrawn` before the `TurnCompleted`, and `HarnessInput::Forget` takes it out of the agent's conversation.

### A checkpoint

Every turn in a git repository has two trees in it: `refs/kune/checkpoints/<thread ID>/<turn ID>/start` and `…/end`. What changed in the turn is `git diff-tree -r <start> <end>`; between a turn's end and the next one's start it was someone else. The trees are only in the refs. `ThreadEvent::TurnChanged` has the counts, so a client can show them without asking.

1. `send_message` takes one right before the message goes out (`before_message`), and `on_output` keeps it as the start once `TurnStarted` names the turn (`start`). A turn the agent starts by itself gets one taken then.
2. `TurnCompleted` takes the end (`end`) before the event goes out, so a client that sees a turn end finds both. `end` also compares them, and `end_checkpoints` records `TurnChanged` if files differ. A session that ends during a turn does the same in `end_session`.
3. `forget` drops a withdrawn turn's. `RemoveProject` drops those of all its threads.
4. `GetTurnChanges`, `ReadTurnFile`, and `GetChangedFiles` and `ReadChangedFile` with `ChangesScope::Turns` read them (`changes`, `file`) from the project's folder, since a thread's worktree may be gone and all worktrees share refs.

They are of the whole repository, so a turn's changes include what the user or another agent did in the same folder meanwhile.

### An approval

- From the agent: the parser keeps the CLI's request and reports `ApprovalRequested`; the status becomes `AwaitingApproval`. `ResolveApproval` goes through `Owner::command` to the parser, which answers the CLI and reports `ApprovalResolved`. The owner never resolves one itself.
- From Kune (an MCP tool that needs the user): `ThreadHandle::ask` or `ask_secret`, then `Owner::show_ask` puts it on the agent's running `mcp__kune__<tool>` call. The owner answers these itself (`answer_ask`). They're denied if the caller stops waiting or the turn ends.
- A secret's value (`ProvideSecret`) goes through `provide_secret` to a file the session owns. No event, log or database row has it. `ProvideSavedSecret` answers with the file of one the project has (`SecretAnswer::Saved`), which outlives the session.

### Using apps

1. Computer use is on while `Computer` has its settings, a `ComputerUse` (`HostConfig::computer_use`, `Host::set_computer_use`). `Setup` and `LaunchSpec` carry whether it is, since a session lists its tools once.
2. A tool call gets its thread's `Hands` (`Computer::hands`), which starts the thread's `computer_use::Agent` the first time. The next call of that thread waits until they're gone.
3. A thread's first call of any of these tools asks the user (`McpBackend::hands`): an `Ask` with an `action`, so full access doesn't skip it, and `computer_use`, so clients ask it in their own way. A yes (`Permission`) is for that thread and covers all apps, typing included, until the host stops; a no lasts until the thread's next turn. It used to be asked per app, and again for typing: going back to Kune each time was too much. With `ComputerUse::ask` off, nobody is asked (`Hands::permission`).
4. With `ComputerUse::typing` off, `use_window` refuses a list with `Type` or `Press` before doing any of it. Blocked apps are left to the engine (`computer_use::block`).
5. `Owner` tells `Computer` what the thread does: `begin_turn`, `end_turn` (hides the cursor), `halt` (an interrupt or stop: ends even a half-done list of actions and refuses calls until the next turn), `end_session` and `forget`.
6. Escape pressed twice comes the other way: `Computer::escape` halts the agent at once, and `computer::stop_on_escape`, a task of the host's, ends its turn like the stop button does.

### A project's secrets

`commands::save_secret` writes the file before the name is in `Project::secrets`, and `remove_secret` deletes it before the name goes, so a listed name has a value. `find_secrets` gives a message's `ContentBlock::Secret`s their paths, and refuses the message if the project doesn't have one or its file is gone. `RemoveProject` deletes the project's folder, `HideProject` keeps it.

### A subagent's output

It arrives on the same connection as the thread's: from Claude Code as lines with a `parent_tool_use_id` (`Subagents`), from Codex as notifications for another Codex thread, read by a nested `Parser` (`Child`), from Grok as updates of another session, whose first message names the call in `_meta.taskCallId`. All report `SubagentUpdated` and `SubagentItem`, which name the call that started it. `Owner::emit` cuts long tool output with `subagent::cut_output`.

### Background work

A command or subagent that outlives what started it is reported with `BackgroundStarted`, and its end with `BackgroundFinished` and an `ItemKind::BackgroundEnded`, in the running turn or, with none, outside any. Only the thread's own agent's work is told of, not what its subagents start.

- Claude Code: `task_started` with `is_backgrounded` (`Parser::background_started`), then its `task_notification` (`background_ended`). Claude starts a turn by itself right after.
- Codex: a command still running at its turn's end is completed there and kept in `Parser::background`; its `item/completed` comes after the turn, completes the same call again and adds the end. A subagent's comes from `child_notification`, once the turn that set it to work (`Child::turn`) is over. Both are reported as started when that turn ends (`finish_turn`, `children_left`). What an interrupt stopped is never listed and ends in silence. Codex starts no turn for it.
- Grok: `task_backgrounded`, then `task_completed` for a command; for a subagent the call completes at once and `subagent_finished` comes after the turn Grok starts by itself.

`StopBackground` ends one of them by its call (`HarnessInput::StopBackground`, each parser's `stop_background`): Claude Code takes a `stop_task` control request, for commands and subagents alike. Codex takes `thread/backgroundTerminals/terminate` for a command; a subagent gets a `turn/interrupt` on its own thread, its commands are terminated and its approvals withdrawn (`stop_children`). Grok takes `_x.ai/task/kill` or `_x.ai/subagent/cancel`. Nothing is reported until the harness says it ended.

### A goal

A message `/goal <condition>` makes the agent go on until the condition is met. The thread has the goal in `ThreadState::goal`. It's one turn of Kune's, however long it takes, with an `ItemKind::GoalChecked` each time the agent stopped short of it and one for how it ended. `ClearGoal` goes to the parser through `Owner::clear_goal`, which starts a session if there's none, and stops the running turn too. If the thread has moved on to another model, the goal is only dropped here.

**Claude Code** does it in one turn of its own, where a small model checks after every answer:

1. **Set:** Claude's own answer, "Goal set: …", becomes a `GoalUpdated` and isn't shown (`Parser::command_answered`).
2. **Not met:** Claude prints what it's told to go on with (`goal_not_met`). That's a `GoalUpdated` with one more check, and an `ItemKind::GoalChecked` in the turn.
3. **Met, or found impossible:** nothing is printed; it's only in the session's log. So with a goal set, `Parser::result` holds the turn's end (`held`) while `goal::verdict` looks there, and `looked_up` puts the verdict into the turn before `release` ends it. `may_have_met_goal` leaves out the ends that can't have a verdict. Any output of a next turn releases it too.
4. **Resumed or copied:** the conversation still has its goal, which Claude doesn't say, so `Parser::start` looks it up (`goal::active`).

`Parser::clear_goal` sends a `/goal clear` of Kune's own, whose answer and `result` are swallowed (`Clearing`), and interrupts a running turn, since Claude takes no command before its end.

**Codex** has the goal on its thread (`thread/goal/set`, `get`, `clear`) and works on an active one in turn after turn, each started by itself as the last one ends. The agent itself says when it's reached or blocked:

1. **Set:** `set_goal` sends the turn's settings first (`thread/settings/update`), as no `turn/start` carries them. The goal is reported from `thread/goal/updated`.
2. **Between Codex's turns:** `turn_completed` keeps Kune's turn open while the goal is active (`await_next_turn`, `Turn::between`). The next `turn/started` counts as a check that found it not met (`next_turn_started`); if none comes in time, the turn ends (`no_next_turn`). Steers sent meanwhile wait for it.
3. **Reached or blocked:** noted in `goal_updated`, told at the turn's end (`report_verdict`), after the answer. A blocked goal stays.
4. **Outside a turn of Kune's** the goal is never active, or Codex would start working by itself: `rest_goal` pauses it when a turn ends, and `resume_goal` sets it active again once the next message's turn runs. Resuming a thread with an active goal starts a turn at once, even for a session prepared early, so `thread/goal/get` comes before `thread/resume`, and a pause if it's needed.

A copy made with `thread/fork` has no goal.

### A worktree

- `CreateThread` with `worktree` is a `Checkout::New`: under `worktrees::lock`, `worktrees::create` picks a branch and folder, runs `git::add_worktree` and copies the ignored files asked for. If the thread can't be stored, `undo`.
- `ensure` brings a missing one back from its branch before an agent starts there.
- `remove_archived` (archiving with `remove_worktree`) and `remove_all` (removing a project) delete clean ones.

### A terminal

- `Terminals::open` starts the shell from `HostConfig::shell` (`Host::set_shell`), or without one this device's usual (`usual_shell`), in a PTY (`portable-pty`) with three threads: reading its output into the `Log`, writing input and sizes in the order they came, and waiting for it to end.
- `forward` runs per subscription. `Log::next` picks what a client that has everything up to `since` gets: the rest, or a `reset` and what's left when the log no longer goes back that far. Output that anyone was sent before is marked as a `replay`.
- It starts in the `folder` asked for if `can_start_in` allows it, or else in the root. `forward` sends a `TerminalFolder` when `ShellFolder::get` has a new one, once the output pauses: a shell prints its prompt after going elsewhere.
- It ends with `CloseTerminal`, with the host, or when nobody has watched it for `ABANDONED`: a client that's gone for good can't close it.

### An agent starting a thread

`mcp`'s `start_thread` calls `McpBackend::start`: `delegator` checks the depth, `approve` asks on the caller's card unless it has full access, `commands::create_thread` makes the thread with `parent`, the caller's access and (unless it gets its own worktree) the caller's checkout, then `send` is an ordinary `SendMessage`. `settle` follows the host's events until the thread stops working. `message` and `interrupt` are the follow-ups.

### Providers

`Core` keeps a `HarnessStatus` per harness, in memory only. `begin` refuses a second activity; `refresh_one` checks the account and latest version and can be overtaken. `sign_in` answers at once and goes on in `run_sign_in`, whose token tells a stale task from the current sign-in. Every change is a `HarnessUpdated`.

### Recent folders

`ListRecentFolders` → `recent_folders::list` asks each `Harness::recent_folders`, which reads the folder from the CLI's newest session logs (`projects/*/` for Claude Code, `sessions/<year>/<month>/<day>/` for Codex; for Grok the names of the folders in `sessions/` say it). `merge` turns them into project roots: a folder in a repo becomes the repo, a worktree the main checkout. It leaves out what's a project already, gone, temporary, named by a UUID (made by a tool), the home folder or a drive.

### Usage and its forecast

1. `usage::watch` ticks while `HostConfig::watch_usage` is on (the app sets it). `Activity::is_due` picks the harnesses to ask: often while a thread works, once more when it's done or a limit has reset, now and then otherwise, and never one no thread has used for a week. `refresh_one` asks too, whenever the status is refreshed.
2. `usage::refresh` calls `Harness::usage`, which gives `UsageLimit`s without a forecast. If it fails, what was known stays.
3. `record` keeps a `UsageSample` per limit in the store, adds each `forecast` and puts it all in `HarnessStatus::usage`.
4. `forecast` compares how long the rest lasts with the time to the reset, and says when it runs out or how much is used by then. The pace is the mean of the whole window's, known from the first check on, and the recent one from the samples (`recent_pace`), which end at a reset.

Signing out forgets the limits and the samples (`forget`), as the next account's are others.

## Changing things

**A new command**
1. `crates/protocol/src/command.rs`: the `Command`, a `Reply` if none fits; bump the minor version in `version.rs` and pin the JSON in `tests/wire.rs`. If it changes state, maybe an event in `event.rs` and its reducer arm in `state.rs`.
2. `policy::check`, which names every command so a new one doesn't compile until it's decided. One a remote device may not use also goes in `tests/callers.rs`.
3. An arm in `commands::handle`. One for a running thread is a `ThreadCommand`, handled in `Owner::command` (decide what it does while `stopping`, too).
4. A method on `Client` in `crates/client/src/client.rs`, and a test in `crates/host/tests`.

**What a handoff tells**: `tell`, `user_text` and `tool_text` in `handoff.rs`. A new item kind needs a decision in `conversation` (is it worth telling) and `by_agent` (does it prove the agent was there). `entry` in `crates/mcp/src/tools.rs` is the same thing looked up.

**A field on a stored type** (`Project`, `Thread`, an event or anything in one): `#[serde(default)]` or `Option`, no migration. Fix the literals: for `Thread` that's `commands::create_thread` plus tests here and in other crates.

**A migration**: only for a real column: keys, foreign keys, ordering, or something too big for the JSON every client gets (a project's `icon`). Append to `MIGRATIONS` and never edit a shipped one; `user_version` counts them and each runs in its own transaction. Add a test in `store.rs`.

**A new harness**
1. An ID in `HarnessId` (`crates/protocol/src/model.rs`).
2. `harness/<name>.rs` implementing `Harness`, with a parser implementing `Protocol` if it's a child process; export it in `harness.rs` and `lib.rs`. `Binary`, `Process` and the helpers in `harness/cli.rs` do most of the CLI side. Put every choice its levels, models and efforts need in `info()`, since clients show only that. Name its tools for timers and monitors in `leaves_waiting`.
3. `harnesses` in `crates/kune/src/local_host.rs`.
4. UI by ID: `crates/ui/src/harness_icon.rs`, slash commands in `crates/thread_view/src/commands.rs`, names in its `tools.rs`, `compact_points` in `crates/settings_ui/src/providers.rs`, `install` in `crates/app_shell/src/welcome.rs`. The `harness` parameter of `start_thread` in `crates/mcp/src/tools.rs` names them too.
5. Fixtures, parser tests and a fake CLI test like `tests/codex.rs`.

**Another endpoint for Claude Code**: an ID in `HarnessId`, also in `is_claude_endpoint`; a constructor in `endpoint.rs` beside `Endpoint::ollama`, with `refresh` and `context` asking the right server; a method like `ClaudeCode::ollama`; then steps 3 and 4 above, where the icon and the names in `tools.rs` go by ID.

**How the forecast is made**: `forecast` and `recent_pace` in `usage.rs`, with the constants on top. They're pure, so try a change in the tests there.

**A new thing harnesses report**
1. A `ThreadEvent` or `ItemKind` in `protocol`, and its arm in `ThreadState::apply`.
2. Each harness's parser, and `Child::report` in `codex/parser/subagents.rs` if a subagent can send it.
3. `Owner::on_output` or `Owner::emit` only if the host has to act on it. Something too big for an event gets its own `HarnessOutput`, as `GeneratedImage` has.
4. `FakeHarness`, if host or UI tests need it; `crates/thread_view` to show it.

**A new tool kind**: `ToolKind` in `protocol`; `tool_kind` and `tool_title` for Claude Code; `tools::calls` for Codex and `tools.rs` for Grok, with the input fields Claude Code's tool has; `crates/thread_view/src/tools.rs`, `timeline.rs` and `blocks.rs`; `entry` in `crates/mcp/src/tools.rs`. Only a new name for an existing kind: just the first parser function.

**A new MCP tool**: see [`mcp`](mcp.md#changing-things). Here it's a method of `McpBackend`. One that needs the user's yes calls `approve` with the tool's exact name, or its card won't attach to the call.

**A new setting that restarts sessions**: `Running::needs_restart` and `Wanted::fits` in `warm.rs` have to agree, or a prepared session is wrongly used or never fits.

**A new fixture**
- Ollama: `tests/claude_code.rs` has a fake server (`fake_ollama`). `the_real_cli_works_on_ollama` runs a real one with its first model: `cargo test -p host --test claude_code -- --ignored ollama`.
- Codex: add a scenario to `scripts/record-codex.ts`, run `bun scripts/record-codex.ts <scenario>` (real turns on the signed-in account, with the cheapest model by default), then add a `fixture!` and a test in `codex/parser/tests.rs`. Paths and account details are scrubbed; check anyway. `subagent` isn't in the script, so it can't be recorded again that way.
- Grok: the same with `bun scripts/record-grok.ts <scenario>`, which writes both files and refuses to save a line with personal data in it.
- Claude Code: no recorder. Run `claude` with the flags in `ARGS`, save its stdout as `<name>.jsonl` and what was written to it as `<name>.stdin.jsonl`, and scrub them by hand. `goal.log.jsonl` has the lines about the goal from that session's log.
- `replay` in the parser tests plays Kune's side from the recorded stdin, so both files have to come from one session.

## Gotchas

### State and store

- `Shared::with` runs on the blocking pool, since it may touch SQLite. Never hold the lock across an await.
- Store first, then `emit`: no client may see a change a crash would lose.
- Rows are protocol types as JSON.
- No session outlives the host: at start, threads stored as working become idle (`set_idle`, which also clears errors that older versions stored for a Windows shutdown), and each owner ends the sessions its log still has open (`end_stale_sessions`).
- `unread` is set when a turn ends, except on threads agents started: those report to their agent. Marking, muting, pinning, hiding and a new config leave `updated_at` alone, or lists would reorder.
- A hidden project (`HideProject`) and its threads stay in the store but out of `HostState`; `CreateProject` in the same folder brings them back.
- Retries: a `thread_id` or `message_id` the host already has is answered as done, since the first reply may have been lost.
- Remote callers may do everything but sign harnesses in: OAuth ends in a browser on the host's machine.

### Threads

- The owner is the only writer of its thread's events and lives as long as the thread. Its folder is fixed when it starts; the harness is looked up for every message.
- There's no record of what an agent was told. Every message carries all its agent missed, so whatever an agent answered to, it knows everything before. Sending a message without `hand_off` would break that for good.
- A handoff has a turn of its own, so a message taken back takes it along (`withdraw`), and one whose message came to nothing is reused (`handoff::unused`).
- Which model a session is with is `Session::picked_model`. Sessions from before it existed go by what the harness reported, and one that's unknown counts as the same model, or a thread would hand over for nothing.
- Changing the model or harness during a turn leaves that turn, its steers and its approvals with the old agent.
- Held text is flushed before any event, snapshot or replay, so nothing arrives twice. With an item streaming, subscribers get a snapshot, not a replay, since deltas aren't stored.
- Input goes to the harness with `try_send`: waiting on it while it waits for us to read would hang both.
- Sessions stay up between turns, until they've been [unused](#stopping) for a while. A new effort, fast mode, `suggest` or compaction point restarts the session at the next message or `PrepareSession`, in the same conversation; another model gets [its own](#a-handoff). Access applies live.
- Loops, scheduled prompts and monitors live in the agent's process and aren't reported as background work, so a session whose agent ever made one (`Harness::leaves_waiting`) is never ended as unused: nothing says when they're over. Neither is one that was given a secret, whose file goes with it.
- What was allowed "for the session" is asked again after an unused one was ended. The thread's status doesn't change, a failed one's neither (`ending_unused`), or lists would reorder.
- `take_back` is decided when the turn ends, not when it's asked, so an answer that arrives in between keeps the message.
- An idle compaction (`compact_idle`) runs shortly before the prompt cache expires, as the whole context would be paid for again after. It's a turn while the thread still counts as idle, so nothing notifies, and the `/compact` nobody sent is left out of the events. One try per expiry, or a failing one would repeat forever.
- Subagents' output is cut because a thread's snapshot holds all of it and must fit one frame.

### Files, branches, images

- Paths are relative to a `FileRoot`; what they lead to, through symlinks too, must stay inside it. Deleting means the host's trash.
- `write` never undoes someone else's change: it compares the file with the hash the client read (`version`), under a lock, and writes nothing if it's another. It writes in place, not over it with a new file, so permissions and links stay, and in the encoding the file has (`Encoding`). `read` gives no version for a file that this would damage, as not all of it is valid text.
- Branch switches happen in the folder itself, so every thread in it moves along; refused while one works there.
- Linux watches each listed folder, and the folder of each file that was read (inotify isn't recursive), so `serve` tells the `Watch` about both. Elsewhere it's one recursive watch.
- Attachments, shown and generated images are copied into `attachments_dir`; `GetAttachment` reads nothing else. Nothing cleans it up.
- On Windows, network paths are refused before the file system sees them: looking at one signs the user in there.
- SVGs linking to other images are refused: GPUI would open those paths on the viewer's device.

### Terminals

- Nothing about them is stored. After a restart a client's terminal is unknown, and `forward` answers `TerminalExited` without a code.
- ConPTY prints `ESC [ 6 n` first and waits for the answer before it starts anything, so a test that opens a terminal has to answer it.
- On Windows the output only ends once the console is closed, so `terminal-wait` closes it when the shell ends, then waits for the rest of the output (`DRAIN`).
- PowerShell and Git Bash don't move their process along with `cd`. So on Windows `report` has PowerShell, Git Bash and cmd print their folder with the prompt (`ESC ] 9 ; 9`), and `ShellFolder::read` finds it in the output. A profile that sets `PROMPT_COMMAND` in Git Bash undoes that, and other shells there (WSL, nu) aren't followed: they start in the root again. Elsewhere it's the process' folder, so PowerShell isn't followed there.
- What a program prints can pass for the shell's folder, so `can_start_in` refuses other servers' (`on_another_share`).
- `portable-pty`'s `kill` reports success as an error on Windows.
- cmd takes what follows a `/` in its own path for options and quits, so `program` rebuilds the path with backslashes.
- Whether a program is there is checked without following links: those from the Microsoft Store can't be.
- `CLAUDECODE` is taken out of the shell's environment, or `claude` won't start in it when Kune was started from Claude Code.
- Removing a worktree first ends the shells started in it (`close_in`), as on Windows they'd block it. One that only `cd`ed there still does. `delete_folder` tries for a moment before giving up, as `HeadWatch` runs git there right after a commit.

### Checkpoints

- A turn can have none (no repository, git failed) or only a start (the host crashed), so look before using them.
- They're of the whole folder: threads working in the same one at the same time have each other's changes in theirs. So does a turn with what background work did meanwhile, while what that does between turns is in none.
- The owner waits for them, so a message can't overtake one, but only for `LIMIT`. After that the thread gets no more until the host restarts, or every message would wait that long.
- What's left out of them is in [`git`](git.md#gotchas). Worktrees share their repository's refs, so a thread's outlive its worktree.
- An idle compaction's turn has none.

### Worktrees

- One at a time, under `worktree_lock`: names are looked up before they're taken, and a retried `CreateThread` must wait for the first.
- Where they go and the options for threads agents start are host config (`set_worktrees`), so a remote client can't choose a path.
- Deleting loses ignored files only. One with uncommitted changes, on no branch, or used by another thread stays, and branches always do. It's moved aside first, which fails as a whole on Windows while a program runs in it.
- A missing folder comes back at the same path, because agents find their sessions by folder. So a new worktree never gets a path a known thread has, hidden ones included.
- Renaming a branch leaves the folder's name, since the agent is running in it. Refused once it's pushed or the agent switched away.

### All harnesses

- Adapters make turn and item IDs and never send session events; those are the owner's.
- Start every CLI with `harness/cli.rs`'s `command`, which gives it the `PATH` it needs and, on Windows, keeps a console from flashing up. It needs `kill_on_drop` too.
- An update that failed isn't followed by a check, which would replace its error.
- TLS uses rustls on `ring`: aws-lc-rs needs CMake and NASM on Windows.
- An installer changes `PATH` only for programs started later, and on macOS an app opened from the Finder never has the shell's. `install_dirs` is why an agent installed while Kune runs is still found.
- Finding a CLI isn't enough: npm's and Bun's `codex` is a script that needs `node` on `PATH`. So `shell_path.rs` asks the login shell for its `PATH`, once, and again in `Binary::locate` when a CLI isn't found elsewhere. A slow profile makes that slow, so `Binary::new` and `set_path` don't look there; `Harness::load` and `check` do.

### Claude Code

One `claude -p` stream-json process per session.

- Undocumented: `--permission-prompt-tool stdio` (approvals arrive as `can_use_tool` requests), `--thinking-display summarized` (newer models send empty thinking otherwise), `rewind_conversation` (for `Forget`, by the item ID sent as the message's `uuid`).
- `--permission-mode` is always passed, so a user's own default can't skip approvals. `--allow-dangerously-skip-permissions` only lets a session switch to full access later. `AskUserQuestion` asks in every mode, bypass included.
- Claude asks before an `rm` it finds dangerous even with full access, e.g. a relative wildcard after a `cd`. `decision_reason` says why (`Approval::reason`); ordinary prompts have none. Without `permission_suggestions` it can't remember a yes, so the approval is `once`.
- The MCP token goes in a private temp file, never on the command line, where anyone on the machine could read it.
- `cli::command` removes `CLAUDECODE` from the environment, which is set when Kune itself runs inside Claude Code. Sessions and `generate` don't.
- A `/name` only runs when it starts the text, so text goes before the list of attachments.
- A handoff's history is a text block before the message's: one block starting with `/name` still runs the command.
- `--fork-session` takes the new conversation's ID from `--session-id`. Resuming one that's gone prints a `result` with `startup_failure_reason` `resume_target_not_found`, only once a message was sent.
- A steered message is echoed (`isReplay`) when Claude takes it in, matched by content; its item waits for that. Steers left at the `result` become the next turn, after an interrupt too.
- `cancel_async_message` drops an unread steer by the `uuid` it was sent with. The answer's `cancelled` is false if Claude has it already. Until it comes, the steer stays in `Parser::steers` with `withdrawing` set, and a `result` doesn't start a turn for it, as none would follow.
- Claude only reports the context window in a turn's `result`, so until the first one it comes from `models::context_window`, by the model `init` names. Not from the `get_context_usage` control request: that gives the auto-compact window. A new catalog model with another window goes in there.
- A compaction's `post_tokens` leaves out the system prompt and tools, so the next call's prompt replaces it.
- It compacts a fixed margin short of its auto-compact window, so the window passed is that much past the point picked.
- How long the prompt cache lasts is only in calls that add to it; ones that only read it renew it for as long.
- Background subagents outlive the turn, so their end comes as a `task_notification`, not with their call's result.
- Every command and subagent sends `task_started` and `task_notification`, subagents' own ones too, without a `parent_tool_use_id`. A foreground command that runs into its timeout goes on in the background, with `is_backgrounded` set.
- The goal's check isn't made while background work runs; Claude checks after the turn that work starts. After several checks in a row without a tool use, Claude ends the turn with the goal still set.
- A goal outlives an interrupt, `--resume`, `--fork-session` and `rewind_conversation`, so `forget` clears the one its message set.
- The SDK's types have an `active_goal`, but it's never sent.
- `stop_task` goes by the `task_id`, not the tool use ID, and answers with success even for a task that isn't there. Claude is told the user stopped it and starts a turn.
- The latest version comes from the release channel `claude update` follows (`autoUpdatesChannel`), so both agree.
- The limits come from the undocumented `get_usage` control request, which needs no turn and costs nothing. `skip_behaviors` leaves out an analysis of the user's sessions. The `rate_limit_event`s of a session don't say how much is used.
- Suggestions need `CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=true`, or Claude may leave them out.

### Claude Code on another endpoint (Ollama)

`ClaudeCode::ollama` makes a second harness of the same CLI, sharing its `Binary`. It has an ID of its own, so its models, defaults and threads are its own too, but no account, limits, updates or path. `HarnessId::is_claude_endpoint` tells the UI.

- `Endpoint::env` follows [`ollama launch claude`](https://github.com/ollama/ollama/blob/main/cmd/launch/claude.go); look there first when a new Claude Code misbehaves on it. `CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST` keeps an endpoint or key in the user's Claude settings from outranking ours, so no separate `CLAUDE_CONFIG_DIR` is needed, and skills and settings still load.
- Ollama gives a model 4k of context on a GPU under 24 GB unless the user raises it, and Anthropic's API has no way to ask for more: a model loaded with more through `/api/generate` is loaded anew, with the default, at the next message. So Kune only checks it, and says what to change.
- The context is only known once the model is loaded (`/api/ps`), and Claude has to be told at its start (`CLAUDE_CODE_MAX_CONTEXT_TOKENS`, or it assumes far more and never compacts in time). So `start` loads the model first; `before_start` in `process.rs` holds what the session is told meanwhile. `PrepareSession` usually has that done before the message is sent. If it fails, `context_for` waits for a message and tries again, and `Parser::fail` puts the reason under it: a session's end alone shows nothing in the thread.
- Claude Code puts a price on every model, so the parser drops the cost (`Parser::on_endpoint`).
- A title asked for during a turn can have to wait behind it, and run into `generate`'s timeout, and the thread keeps its first message as its title.
- No prompt suggestions, which would hold up the next message, and no Auto access, whose checks run on Anthropic's servers.
- The models stay listed when the server goes down, so threads on them keep their picker. The composer's picker checks again whenever it opens.

### Codex

One `codex app-server` per session: JSON-RPC lines without the `"jsonrpc"` field.

- App-servers starting together race for Codex's SQLite and the loser exits, so every start holds `cli::starting` until `initialize` is answered.
- Answer every server request (`-32601` if unknown): an unanswered one hangs the turn.
- Turn settings stick, so every `turn/start` carries all of them; else full access would outlast a switch away.
- Short of full access it runs in the user's own sandbox. On Windows that's another user, so `git` there fails with "dubious ownership"; left alone, since trusting a folder is the user's choice. Full access isn't `never`, which would have Codex refuse MCP elicitations.
- It asks to use an MCP server's tool with an elicitation whose `_meta.codex_approval_kind` is `mcp_tool_call`; `_meta.persist` in the answer keeps it for the session. Elicitations of the server's own are refused.
- Auto-compaction can't be turned off, and its limit is capped at 90% of the model's window.
- It refuses `turn/interrupt` before `turn/started`, and interrupting leaves commands running, so they're terminated too.
- A command's `item/completed` can come after its turn, or in a later one: don't open a turn for it, as nothing would end that. Codex doesn't say which commands the agent stopped waiting for while the turn still runs, and one that was terminated is `failed` with exit code -1, so `Background::asked` remembers that the user stopped it.
- A handoff's history goes in front of the message's text, or through `thread/inject_items` before a command, which takes no text.
- Any error to `thread/resume` or `thread/fork` counts as the conversation being gone.
- The app-server runs no slash commands; `commands.rs` maps `/compact`, `/review`, `/init` and `/goal`.
- Pausing a goal that's complete brings it back, so look at its status first.
- A failed turn leaves the goal `blocked` too; its error says why, so no check is shown.
- Questions come as async agent messages whose turn doesn't wait, so their approvals outlast the turn and late answers start a new one.
- Models come from `model/list`, since they differ by plan. Its input count includes cached tokens, so they're subtracted.
- Which windows its limits have, and which is `primary`, depends on the plan, so a limit's ID has the window's length, not its place.
- Generated pictures are megabytes: they go to the host as `GeneratedImage`, never in an event.
- The MCP token goes in the `thread/start` config over stdin, off the command line.

### Grok

One `grok agent stdio` per session: ACP, with xAI's own methods and updates under `x.ai`. 2.0 or later only.

- **It reads Claude Code's settings.** `bypassPermissions` in `~/.claude/settings.json` makes Grok allow everything, whatever mode it's started in. Only a `PreToolUse` hook that answers `ask` wins over that, so every session loads `gate`'s plugin and Kune decides (`approvals::allowed`), full access included. Never start a session without it.
- The hook is `failClosed`, so a gate that can't run refuses calls. A new Grok tool is gated until it's added to `UNGATED`; the question and tool search tools fail when they're gated.
- Never answer with one of Grok's "always allow" options: they're saved to disk and outlast the session. Kune keeps "allow for session" itself (`Parser::granted`).
- There's no Auto access: under the gate Grok's own auto mode would ask about everything.
- Composer models have Cursor's tools under Cursor's names, so `tools.rs` and `UNGATED` know both sets.
- Grok starts turns of its own (background work ending, a steer that came too late). Their `promptId` has a prefix, ours is a plain UUID; only `turn_completed` ends them.
- A steer settles as `delivered`, `cancelled` or `queued_for_next_turn`; after the last one Grok runs it as a turn of its own.
- A subagent's permission request can carry the parent's session ID, so calls are looked up by their ID alone.
- `_meta.totalTokens` of 0 means it wasn't counted, not that the context is empty.
- In a folder it doesn't trust, Grok loads neither the project's skills nor its instructions (`AGENTS.md`), hooks and MCP servers, and no setting lets in only some of them. Adding a project to Kune counts as trusting it (the user's decision), so `cli::command_in` turns the check off with `GROK_FOLDER_TRUST=0`; nothing is saved. The project's own allow rules, hooks and plugins must not get past the gate: `the_real_cli_asks_in_a_project_that_allows_all` tries.
- A skill whose name is taken only runs by its `invocableAs`, and Grok's own by `builtin:` where `inspect` says `bundled:`.
- The CLI also offers other companies' models, billed by the token on top of the plan; `in_plan` leaves them out.
- The point it compacts at can't be set per session, and forks aren't used: `start` answers `Lost`, so the host hands the conversation over.
- With Composer 2.5 a one-word answer often never arrives (CLI 2.0.30, most often after a resume): the turn ends well with only its reasoning, though the answer's tokens are counted. It happens without Kune too. So live tests ask for sentences where they can.
- `grok -p` always saves its session, so `generate::forget` deletes it. Without `--no-auto-update` the CLI may replace itself while it runs.

### Agents' tools

- Delegation goes one level deep (`MAX_DEPTH`): threads an agent started can't start or message others, so agents can't fan out without end. Agents can only stop threads they started.
- `show_image` only reads from the thread's folder: a remote device may be looking.
- `request_secret` always asks, full access included. The file is readable by this user only and goes when the session ends. Codex's Windows sandbox user can't read it, so such commands run outside the sandbox. It's refused if the secrets folder is inside the thread's.
- `request_approval` always asks too, and a yes is for that call only: `Owner::ask` lets nothing with an `Ask::action` through on its own, not even after an older client answers "allow for session".
- Every computer tool has to get its `Hands` from `McpBackend::hands`, which is what asks the user. `list_windows` too: titles say what they're reading or writing.
- `Computer` is outside `Core`'s lock, so that stopping an agent never waits.
- A project's secrets are plain files that only this user can read, like the session's: agents need to read them from a shell. The path is the same for as long as the name is there, so what an agent was told earlier stays right after a restart or a new value.
- `handoff.rs` passes the paths on to the next agent, but `read_thread` gives other agents only the names.

## Tests

- `cargo test -p host`; needs `git` on `PATH`. `cargo test -p host -- --ignored` runs the real CLIs and costs a few tokens.
- `tests/` drives a real `Host` over `Connection`s, one file per area (`threads.rs`, `checkpoints.rs`, `approvals.rs`, `warm.rs`, `worktrees.rs`, `handoff.rs`, …), with a `FakeHarness` whose builder picks the script (`holding`, `asking`, `calling`, `delegating`, …) and the `Client` helper in `tests/common/mod.rs`.
- `tests/claude_code.rs`, `tests/codex.rs` and `tests/grok.rs` are their own fake CLIs (`harness = false`): the binary plays the CLI when started as one, replaying a fixture. Add new tests to its `TESTS`; helpers are in `tests/common/fake_cli.rs`. The binary has to answer every command the adapter runs, `--version` included: one it took for a test run would start all the tests again, each starting more. `run_tests` refuses that (`RUNNING`); keep it so.
- Parser tests (`harness/*/parser/tests.rs`) replay recordings from `tests/fixtures`. Codex's `replay` also checks that every request Kune makes matches the recorded one.
- `mcp_backend.rs`, `store.rs`, `secrets.rs` and some small modules have unit tests beside the code.
