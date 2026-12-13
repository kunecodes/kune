# thread_view

One open thread, as a workspace tab. For now a placeholder: the thread's title and how many items it has. The message list, composer, tool call cards and approvals panel come next.

## API

- `ThreadView::new(thread_id, cx)`: opens the thread's `ThreadStore` with `Client::open_thread` and holds it, so the view keeps the thread's stream subscribed until it's dropped (see [client](client.md#threadstore)). Re-renders on `ThreadStore` and `HostStore` changes.
- `.thread_id()`, `.store() -> &Entity<ThreadStore>`.
- `.focus_composer(window, cx)`: moves focus to where you type a message. Until the composer exists, that's the view itself.
- Implements `Focusable`; its root has the `ThreadView` key context.
- `ThreadStatusIcon::new(ThreadStatus)`: the status at icon size (14px), shared by the tabs and the sidebar: a muted `Spinner` while running, an amber dot while awaiting approval, a red dot after an error, and a muted chat bubble when idle.

## Dependencies

- `gpui`
- [`client`](client.md), [`protocol`](protocol.md), [`ui`](ui.md)
