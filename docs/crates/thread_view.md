# thread_view

One open thread, as a workspace tab: the timeline above, the composer below, both in a centered reading column (760px max, 20px side padding).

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

- `thread_view::init(cx)`: registers the `Interrupt` command. Call once at startup, after `keymap::init`.
- `ThreadView::new(thread_id, window, cx)`: opens the thread's `ThreadStore` with `Client::open_thread` and holds it, so the view keeps the thread's stream subscribed until it's dropped (see [client](client.md#threadstore)).
- `.thread_id()`, `.store() -> &Entity<ThreadStore>`.
- `.focus_composer(window, cx)`: focuses the composer.
- Implements `Focusable`; its root has the `ThreadView` key context, and the composer is inside it.
- `ThreadStatusIcon::new(ThreadStatus)`: the status at icon size (14px), shared by the tabs and the sidebar: a muted `Spinner` while running, an amber dot while awaiting approval, a red dot after an error, and a muted chat bubble when idle.

| Action | Label | Description | Group | Default |
| --- | --- | --- | --- | --- |
| `Interrupt` | Stop | Stops the running turn | Threads | `escape` (in `ThreadView`) |

## Timeline

- A `gpui::list` over a `ListState::new(count, ListAlignment::Bottom, px(1024.))` with `FollowMode::Tail`: GPUI keeps the end in view while items grow, stops following when you scroll up, and starts again when you scroll back down.
- `ThreadStoreEvent`s become list calls: `Reset` → `reset(len)`, `ItemsInserted { range }` → `splice(start..start, len)`, `ItemChanged { index }` → `splice(index..index + 1, 1)`. So a streaming message re-measures one row.
- A "jump to bottom" button (centered, 12px above the composer) shows while `is_scrolled_to_end()` is `Some(false)`; it turns tail-following back on. The list's scroll handler re-renders the view so the button keeps up. Sending a message also turns following back on.
- Rows are plain text for now, 6px above and below (20px at the ends):
  - User message: a right-aligned bubble (`raised`, `border`, 12px corners, at most 80% wide). Text blocks are joined by newlines; images show as `[image]`, file refs as their path.
  - Assistant message: full-width text, with a muted "Interrupted" or "Failed" under it if it didn't finish.
  - Reasoning: a collapsed "Thinking…" row (a spinner while in progress, a lightbulb after) with a chevron. Click to show the text, muted and indented; open rows are kept per item ID.
  - Tool call: one line with the tool kind's icon, the title (the tool name if it has none; monospace for shell commands, truncated) and the status: spinner, green check, red ×, or a muted stop icon when interrupted.
  - Error: a red banner (danger at 10% with a 40% border) with a warning icon.
  - Unknown kinds render nothing.

## Composer

- A borderless, unfilled multiline `TextInput` (1 to 10 rows) with `submit_on_enter`: enter sends, shift-enter adds a line. It sits in a `raised` box with a border and 12px corners, with the button below it on the right.
- Send (accent, arrow up) is disabled while the text is blank, while a send is in flight, and while a turn runs. Typing still works during a turn; the host refuses `SendMessage` then anyway.
- Sending clears the composer and calls `Client::send_message` with one text block. If that fails, the text comes back, unless something new was typed meanwhile. Failures are otherwise only logged.
- While `active_turn` is set the button is Stop, which calls `Client::interrupt`. Escape does the same; when no turn runs, escape passes on.
- Auto-title: when the first user message is sent to a thread still titled `DEFAULT_THREAD_TITLE`, and the send succeeds, the thread is renamed to the message's first non-blank line, cut to 60 characters at a word boundary (if that keeps at least 40) with "…".

## States

- Loading: a spinner while `is_loading()`.
- Empty: the harness's name ("Claude Code", "Codex", or the raw ID), where it runs ("On branch …, in its own worktree" or "In the project folder") and "Send a message to start".
- Disconnected: a banner above the composer from `ConnectionStatus`: amber while connecting or reconnecting (with the attempt), red with the error when disconnected.

## Tests

- `title.rs`: unit tests for the auto-title.
- `tests/thread_view.rs`: against a real `Host` with a `FakeHarness`, over an in-process transport, in a temporary git repo. It types a two-line message into the composer and presses enter, waits for the user message and the streamed reply, checks the thread got the first line as its title, then sends again and checks the title stays.

## Not yet

- Markdown and code highlighting, tool call cards with output and diffs, the approvals panel.
- Attachments, a scrollbar, copying a message.

## Dependencies

- `gpui`, `tracing`
- [`client`](client.md), [`keymap`](keymap.md), [`protocol`](protocol.md), [`theme`](theme.md), [`ui`](ui.md)
- dev: `futures`, `gpui` with `test-support`, [`host`](host.md), [`identity`](identity.md), [`settings`](settings.md) with `test-support`, `tempfile`
