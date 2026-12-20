# thread_view

One thread, a new thread's draft, or a subagent's read-only timeline, as a workspace tab: timeline above, composer below.

- The view keeps the `Client` it was made with and sends everything through it, whatever tab is active when a reply comes.
- A draft doesn't exist on the host until its first message. The same view then becomes the thread and emits `Created`.
- Drafts have their host check the providers for updates, throttled per host (`updates.rs`): a host never checks by itself.

## Timeline

- The list's entries are blocks (`blocks.rs`), not items: an item, a folded run of calls, a finished turn's work, or the status row. `render` syncs them once per frame and splices only what changed; keep it so that a delta re-measures a row or two.
- Anything that changes a row's height without changing its block (settings, widths) must remeasure it.
- Folded work keeps in view: steered messages, shown images and running subagents.
- Rows arriving live animate; ones from a snapshot or replay just show. Motion runs on `ui::FrameClock` and never with reduce motion.
- One `TextSelection` covers the whole timeline. Splicing must remap its rows, and controls over text need `keep_press`.
- Tool rows read Claude Code's input shapes; Codex's calls are converted by the host. A new Kune MCP tool needs its wording in `tools::kune_tool`.
- Images linked in markdown are loaded per message, with no copy kept: an agent may redraw the same file later.
- Link previews that arrive while text is selected wait, since titles change the offsets.

## Composer

- `can_send` is false while disconnected; what's typed stays.
- Anything unsent is kept in `Drafts` (`drafts.rs`, `drafts.json`, this device only), so call `keep_draft` after changing what the composer holds. A message on its way or queued isn't a draft.
- Drafts of threads and projects that are gone stay in the file: a hidden project can come back.
- If a reply is lost, the message isn't put back: the view warns and offers Retry with the same IDs, so it can't be sent twice.
- Typing starts the agent early (`prepare_session`); opening a thread doesn't, nor does a draft that gets a worktree, which isn't there yet.
- Worktrees by default don't apply to a folder without a commit: the thread runs in the folder itself.
- The offer to compact an idle thread follows this device's setting, on any host; compacting before the cache expires is up to the host.
- Stopping before the agent has shown anything takes the message back into the composer (`taking_back`), but not with a draft typed or messages queued.
- The queue (`settings.follow_up`) lives in the view: closing the tab drops it. Commands can't be steered.
- `/` commands are text the harness runs, listed per harness in `commands.rs`. `$` skills go as `ContentBlock::Skill`.
- `@`, `/` and `$` open `ComposerMenu`, which searches for what's typed after them in the composer itself. With nothing to pick, its keys stay the composer's, so enter sends.
- The menu draws over the timeline and raises the rest of the shelf, so opening it moves nothing. It hides while an approval waits.
- Changing shape (one row or two) is animated from computed heights, as the new shape isn't laid out yet on that frame.
- Pasted bitmaps become PNG: models don't take BMP.
- Attachments live on the host they went to, so moving a draft to another host uploads them again, read back from the old host if the draft came from disk.
- `CycleAccess` and `AcceptSuggestion` bind in `ThreadView > TextInput` so they win over the input's own `shift-tab` and `tab`.
- What's picked (model, effort, access, harness) becomes the default for new drafts.

## Approvals

- They show on the composer's shelf, one at a time, with those of threads this agent started: otherwise a `wait_thread` would hang on a tab nobody is looking at.
- Secrets never go through `resolve_approval`, only `provide_secret`.
- A subagent's approvals are answered on the thread, not in its own view.

## Titles

A thread still titled `DEFAULT_THREAD_TITLE` is titled by the text generation model after its first message, or from its first line if that fails. It runs on the app, so closing the tab doesn't lose it, and never replaces a name given by hand. A worktree's branch starts with the first line's name, so the agent needn't wait, and is renamed after the generated title.
