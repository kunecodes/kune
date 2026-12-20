# notifications

Tells the user when a thread they aren't looking at finishes, fails or needs them, on any host, and when a device asks to pair: a sound, with a system notification while the window isn't active or a toast while it is.

- `Notifier` takes over GPUI's `on_system_notification_response`, so there can be only one; [`app_shell`](app_shell.md) owns it.
- It's triggered by `ThreadStatus` changes in each `HostStore`. Snapshots are compared with the last known statuses, so what happened while disconnected still notifies.
- "Finished" and "failed" wait 600 ms for the status to hold, so queued messages notify only after the last.
- It also marks the thread on screen read, since it's what knows whether the window is active.
- Silent: turns the user stopped, muted and archived threads, the state at launch, and agent-started threads finishing (they report to that agent; their approvals do notify).
- A child's approval counts as seen while its parent is on screen.
- Sounds are made by `scripts/sounds.ts`; they play on their own thread and repeats collapse.

## Per platform

- Windows: our toasts are silent, so only our sound plays.
- macOS: needs an app bundle (`scripts/dev.ts` makes one).
- Linux: the server may add its own sound, and notifications can't be taken back. Building needs `libasound2-dev`.
