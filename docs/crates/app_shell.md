# app_shell

The window's layout: top bar, rail, and the workbench (left sidebar, center, right sidebar, file tree). Owns the sidebar, the `Notifier` and the dialogs.

- Shell-wide actions (tabs, new thread, back / forward) are handled here so they work wherever focus is. With focus in the right sidebar, `CloseTab` closes its tab instead.
- The command palette renders before the settings, so it hands focus back before they take it. The pairing dialog renders after both.
- The workbench and its panels are cached views: they re-render only on their own notify, so nothing in them may read device settings in render. `ThreadView` isn't cached: it reads the clock.
- `Category::id` and `PanelKind::id` are saved; don't rename them.
- Adding a `Category`: a variant and its arms, `ALL`, a `Show…` action, and its arm in `Workbench::render`.
- The right sidebar's tabs are mocks so far.
- Another device that can't be reached shows as a toast here; this device's own host as a banner in the thread view.

## File tree

- Shows the active tab's worktree or project, always through that host's `Client`, for this device too.
- Reveal and Copy Path only exist for this device: another host's paths mean nothing here.
- Follows `watch_files`; a `rescan` re-reads every open folder. Search results don't follow changes.
