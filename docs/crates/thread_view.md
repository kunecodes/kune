# thread_view

One open thread, or a new thread's draft, as a workspace tab: the timeline above, the composer below, both in a centered reading column (760px max, 20px side padding). With no items yet (a draft, or an empty thread), the composer sits in the middle instead (see [Start screen](#start-screen)).

```
┌───────────────────────────────────────────────┐
│                       ╭─────────────────────╮ │
│                       │ Fix the flaky test  │ │  user: right-aligned bubble
│                       ╰─────────────────────╯ │
│ 💡 Thinking… ›                                │  reasoning: collapsed
│ ▣ cargo test -p client                     ✓  │  tool call: icon, title, status
│ The reconnect test races the backoff timer…   │  assistant: full width
│ ⚠ API error: overloaded                       │  error: red banner
│                      [↓]                      │  jump to bottom
│ ● Connection lost. Reconnecting…              │  only while not connected
│ ╭───────────────────────────────────────────╮ │
│ │ Message                                   │ │
│ │                                     [↑]  │ │  send, or stop during a turn
│ ╰───────────────────────────────────────────╯ │
└───────────────────────────────────────────────┘
```

## API

- `thread_view::init(cx)`: registers the `Interrupt`, `StopSession`, `AllowApproval`, `AllowApprovalForSession` and `DenyApproval` commands. Call once at startup, after `keymap::init`.
- `ThreadView::new(thread_id, window, cx)`: opens the thread's `ThreadStore` with `Client::open_thread` and holds it, so the view keeps the thread's stream subscribed until it's dropped (see [client](client.md#threadstore)).
- `ThreadView::draft(project_id, harness, worktree, window, cx)`: a new thread that doesn't exist yet (see [Drafts](#drafts)).
- `.target() -> ThreadTarget` (`Draft(ProjectId)` or `Thread(ThreadId)`), `.thread_id() -> Option<ThreadId>`, `.store() -> Option<&Entity<ThreadStore>>`; `None` while a draft.
- Emits `ThreadViewEvent::Created { project_id, thread_id }` when a draft becomes its thread.
- `.focus_composer(window, cx)`: focuses the composer.
- Implements `Focusable`; its root has the `ThreadView` key context, and the composer is inside it.
- `ThreadStatusIcon::new(ThreadStatus)`: the status at icon size (14px), shared by the tabs and the sidebar: a muted `Spinner` while running, an amber dot while awaiting approval, a red dot after an error, and a muted chat bubble when idle.

| Action | Label | Description | Group | Default |
| --- | --- | --- | --- | --- |
| `Interrupt` | Stop | Stops the running turn | Threads | `escape` (in `ThreadView`) |
| `StopSession` | Stop session | Ends the thread's agent session; the next message starts a new one | Threads | none (in `ThreadView`) |
| `AllowApproval` | Allow | Allows what the agent is asking to do | Threads | none (in `ThreadView`) |
| `AllowApprovalForSession` | Allow for session | Allows it, and the same again until the session ends | Threads | none (in `ThreadView`) |
| `DenyApproval` | Deny | Denies what the agent is asking to do | Threads | none (in `ThreadView`) |

## Timeline

- A `gpui::list` over a `ListState::new(count, ListAlignment::Bottom, px(1024.))` with `FollowMode::Tail`: GPUI keeps the end in view while items grow, stops following when you scroll up, and starts again when you scroll back down.
- `ThreadStoreEvent`s become list calls: `Reset` → `reset(len)`, `ItemsInserted { range }` → `splice(start..start, len)`, `ItemChanged { index }` → `splice(index..index + 1, 1)`. So a streaming message re-measures one row.
- A "jump to bottom" button (centered, 12px above the composer) shows while `is_scrolled_to_end()` is `Some(false)`; it turns tail-following back on. The list's scroll handler re-renders the view so the button keeps up. Sending a message also turns following back on.
- Rows, 6px above and below (20px at the ends):
  - User message: a right-aligned bubble (`raised`, `border`, 12px corners, at most 80% wide), plain text. Text blocks are joined by newlines; images show as `[image]`, file refs as their path.
  - Assistant message: full-width [markdown](markdown.md) in `text`, with a muted "Interrupted" or "Failed" under it if it didn't finish.
  - Reasoning: a collapsed "Thinking…" row (a spinner while in progress, a lightbulb after) with a chevron. Click to show the text as markdown, muted, 12px and indented; open rows are kept per item ID.
- Each message's `Markdown` is kept per item ID and updated with `set_source(text, status == InProgress)` when its row renders, so the deltas that arrive between two frames cost one parse of the message's tail. Collapsed reasoning isn't parsed. The cache is cleared on `Reset` and when a draft becomes its thread.
  - Tool call: one line with the tool kind's icon, the title (the tool name if it has none; monospace for shell commands, truncated) and the status: spinner, green check, red ×, or a muted stop icon when interrupted. While a pending approval points at it, an amber warning icon instead of the spinner.
  - Error: a red banner (danger at 10% with a 40% border) with a warning icon.
  - Unknown kinds render nothing.

## Composer

- A borderless, unfilled, `Large` multiline `TextInput` (1 to 12 rows, 6px side padding, "Ask anything") with `submit_on_enter`: enter sends, shift-enter adds a line. It sits in a `surface` box with 6px padding and a `border` border (`muted` at 60% while the input is focused). A mouse down anywhere in the box focuses the input.
- Two shapes (`composer.rs`, `Shape`):
  - One row, a capsule (23px corners): paperclip, the field, then the model trigger and the send button, all on one 32px row.
  - Two rows (14px corners): the field across the full width, its text lined up with the paperclip, and the controls as a toolbar under it (paperclip left, the rest right).
  - Two rows once the text (or placeholder) has a newline, is wider on one line than the one-row field leaves it (`TextInput::line_width`), or that field would be under 128px. The deck's and the controls' widths are measured each frame with a `canvas`; until the deck is laid out it stays one row.
  - A change of shape animates over 200ms (ease-out quint; none with reduced motion), starting from where the last frame drew things, so a change mid-way turns around smoothly. The corners ease between the shapes; the controls' stay concentric (the box's radius less 7px, at most a circle). The deck shows through a frame anchored at its bottom whose height eases between the two shapes' heights, so the controls' row stays put while the top grows or shrinks, and the field is drawn offset from its new place, easing from where the old shape had it. The target heights and field positions are worked out (one row: 32px; two rows: `TextInput::height_at` the deck's width, plus 4px and the 32px toolbar), since the new shape isn't laid out yet on the frame it starts.
- Controls are 28px: the paperclip (ghost, "Attach files", does nothing yet), the access trigger (a placeholder: a lock and "Supervised", muted, 13px; no menu yet), the model trigger (a placeholder: "Opus 4.7" in medium `text`, "High" muted and a chevron, 13px; no menu yet) and send.
- Send (accent, arrow up) is `hover` with a muted arrow while the text is blank, while a send is in flight (spinner), and while a turn runs. Typing still works during a turn; the host refuses `SendMessage` then anyway.
- Sending clears the composer and calls `Client::send_message` with one text block. If that fails, the text comes back, unless something new was typed meanwhile, and the error shows in red under the composer until the next send.
- While `active_turn` is set the button is Stop (accent, filled square), which calls `Client::interrupt`. Escape does the same; when no turn runs (and in a draft), escape passes on.
- `StopSession` calls `Client::stop_thread` while the thread has a session without `ended_at` (and passes on otherwise). The host ends the session, interrupting any turn, even if the agent ignores `Interrupt`.
- Auto-title: when the first user message is sent to a thread still titled `DEFAULT_THREAD_TITLE`, and the send succeeds, the thread is renamed to the message's first non-blank line, cut to 60 characters at a word boundary (if that keeps at least 40) with "…".

## Approvals

- While the thread has pending approvals, a card sits above the composer (warning at 8% with a 40% border, 12px corners): a warning icon, the first approval's title (truncated) and "+N more" if there are others, its detail muted below, and Deny (ghost), Allow for session (outline) and Allow (accent).
- Answering calls `Client::resolve_approval` for that approval. Its buttons stay disabled from the click until the approval is gone from the store (the host refuses a second answer anyway). If the request fails, they come back and the error shows under the composer.
- `AllowApproval`, `AllowApprovalForSession` and `DenyApproval` answer the shown approval the same way, and pass on when there is none.
- The composer's Stop (and escape) still interrupts the turn, which denies the pending approval.

## Drafts

- New thread opens a draft, not a thread: nothing exists on the host yet, and closing the tab leaves nothing behind.
- The first send creates the thread: `Client::create_thread` with the draft's project, harness and `worktree`, titled from the message the same way as the auto-title. The view then opens the thread's store in place of the draft (the composer, its focus and the start screen stay), emits `Created`, and sends the message to it.
- If creating fails, the view stays a draft; the text comes back and the error shows. If the send fails after that, the thread stays, and the view is that thread.

## Start screen

- With no items, the composer is vertically centered (nudged up 64px), under the harness's name ("Claude Code", "Codex", or the raw ID) and the project with where the thread runs ("kune · project folder", "· new worktree" for a draft, "· branch …" for a worktree thread).
- Shown for drafts and for loaded threads with no items. A thread that was this view's draft also shows it while its store loads, so the switch doesn't flash a spinner. The first item moves the composer under the timeline.

## States

- Loading: a spinner while `is_loading()` (above the composer).
- Disconnected: a banner above the composer from `ConnectionStatus`: amber while connecting or reconnecting (with the attempt), red with the error when disconnected.

## Tests

- `title.rs`: unit tests for the auto-title.
- `tests/thread_view.rs`, against a real `Host` with a `FakeHarness`: typing and pressing enter in a thread streams the reply and titles the thread from the first message only; a draft's first message creates the thread (titled from the message, with the draft's harness), emits `Created`, turns the view into the thread and streams the reply; with an asking harness, `DenyApproval` and `AllowApprovalForSession` answer the shown approval (tool `Failed`, then `Completed`) and the next turn doesn't ask.

## Not yet

- Code highlighting, tool call cards with output and diffs; showing an approval's full input.
- Attachments, a scrollbar, selecting text, copying a message.

## Dependencies

- `gpui`, `tracing`
- [`client`](client.md), [`keymap`](keymap.md), [`markdown`](markdown.md), [`protocol`](protocol.md), [`theme`](theme.md), [`ui`](ui.md)
- Dev: `futures`, `gpui` (`test-support`), `tempfile`, [`host`](host.md), [`identity`](identity.md), [`settings`](settings.md) (`test-support`)
