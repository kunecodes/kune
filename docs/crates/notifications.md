# notifications

Tells the user when a thread they aren't looking at finishes, fails or needs them, on any host, and when a device asks to pair: a sound, with a system notification while the window isn't active or a toast while it is. Also sets the dot on Windows' taskbar icon.

## Map

- `src/notifier.rs`: `Notifier` decides whether and how to notify. `NotifierEvent::Activated` says the user clicked one.
- `src/message.rs`: `message` turns a status and the thread's content into a `Message` (sound and text).
- `src/sound.rs`: `Sound`, the `Player` thread, and `preview` for the volume setting.

## How it works

1. `sync_hosts` subscribes to every client's `HostStore`. `on_host_event` compares each thread's `ThreadStatus` with the last one known. A host's first snapshot only fills in `statuses`, so what's there at launch isn't news. Later snapshots are compared too, so what happened while disconnected still notifies.
2. `status_changed` takes back what was shown for the thread and starts a task. "Finished" and "failed" first wait `SETTLE`, so queued messages notify only after the last.
3. `wants` checks the setting, whether the thread is on screen (`is_viewed`), and whether it's muted, archived or agent-started. It's asked again after the next step.
4. The status doesn't say why, so `Client::load_thread` fetches the thread, and `message` finds the answer, error, approval or question. `None` means there's nothing to tell, as when the user stopped the turn.
5. `notify_thread` plays the sound, then shows a toast or a system notification.
6. A click emits `NotifierEvent::Activated`, and `AppShell::on_notification` opens the thread.

`sync_pairing` does the same for device requests; in the active window the pairing dialog is enough, so only the sound plays. `clear_viewed` runs when the workspace or the window's activation changes: it takes back what's now on screen, and marks that thread read.

`sync_badge` sets the taskbar dot ([`platform`](platform.md)'s `TaskbarBadge`) whenever threads, what's on screen or the theme change. `has_unseen` decides: a thread that isn't on screen is unread or waits for the user. It goes by the threads as they are, not by what was notified, so it's also right at launch and doesn't depend on the notification settings.

## Changing things

- **A new reason for a thread to notify**: its delay in `status_changed`, its setting in `enabled`, its text in `message`. The setting is a field on `SyncedSettings` (`crates/settings/src/synced.rs`) and a row like `notify_failed_row` in `crates/settings_ui/src/categories.rs`.
- **A notification about something else**: follow `sync_pairing`, with its own tag prefix. `thread_of` reads the tag back on a click; to open something other than a thread, extend `NotifierEvent` and `AppShell::on_notification`.
- **A new sound**: an entry in `events` in `scripts/sounds.ts`, run `bun scripts/sounds.ts`, then a `Sound` variant, its `path`, and its arm in `Message::toast_kind`. Change sounds in the script, not the files.

## Gotchas

- There can be only one `Notifier`: it takes over GPUI's `on_system_notification_response`. [`app_shell`](app_shell.md) owns it.
- It marks threads read because it's what knows whether the window is active.
- Agent-started threads finishing or failing say nothing here, since they report to that agent. Their approvals do notify, and count as seen while the parent is on screen.
- Hidden threads still notify; muted ones don't.
- Sounds play on their own thread, and repeats that come in meanwhile collapse. The audio device is open only while something plays.
- Windows: our toasts are silent, so only our sound plays.
- macOS: system notifications need an app bundle (`scripts/dev.ts` makes one).
- Linux: the server may add its own sound, and notifications can't be taken back. Building needs `libasound2-dev`.

## Tests

`cargo test -p notifications`: `src/notifier/tests.rs` plays a host over a fake transport and records sounds through `with_player`; the dot is checked through `TaskbarBadge::is_shown`; `sound.rs` checks that every sound decodes.
