# notifications

Tells the user about threads they aren't looking at, on any host, and about devices asking to control this one: a sound, with a system notification while the window isn't active or a toast while it is.

## API

- `Notifier::new(workspace, window, cx)` — an entity; keep it for as long as it should notify. Call after `client::init`, `devices::init`, `settings::init` and `ui::init`. [`app_shell`](app_shell.md) owns the only one: it takes over the app's `on_system_notification_response`.
- `NotifierEvent::Activated(Option<ThreadRef>)` — the user clicked a notification, or a toast's Open. The owner brings the window up and shows the thread; `None` for a pairing request.
- `Sound` — `Done`, `Approval`, `Question`, `Failed`, `Pairing`.
- `preview(cx)` — plays `Done` at the current volume, cutting off what plays; for the volume setting.

## What notifies

| Moment | Sound | Text (under the thread's title) | Setting |
| --- | --- | --- | --- |
| A turn finished | `Done` | "Finished: " and the answer's first paragraph, without its markdown | `notify_finished` |
| It asks for permission | `Approval` | "Needs your approval: " and the approval's title | `notify_needs_you` |
| It asks a question | `Question` | "Has a question: " and the first question | `notify_needs_you` |
| It asks for a secret | `Question` | "Needs a secret: " and which | `notify_needs_you` |
| A turn failed or the agent crashed | `Failed` | "Failed: " and the error | `notify_failed` |
| A device asks to control this one | `Pairing` | "Laptop wants to control this device", "Open Kune to approve or deny it" | always |

A thread on another device has the device's name after its title. Details are cut at 160 characters.

Nothing notifies for:

- A thread on screen: the active tab's, in the active window. A child's approval counts as on screen while its parent is, which [shows it](thread_view.md).
- A turn the user stopped (`interrupted_turns`), also one withdrawn with its message, or a session that was stopped under it.
- A turn followed right away by the next one: "finished" and "failed" wait 600 ms (`SETTLE`) for the status to hold, so queued messages only notify after the last.
- Threads an agent started (`Thread.parent`) finishing or failing; they report to that agent. Their approvals and questions do notify.
- Archived threads, and whatever state threads are in when a host is first seen (launch).

## How

- The trigger is a thread's `ThreadStatus` changing in its host's `HostStore`, for every client in `Hosts`. Snapshots after a reconnect are compared with the last known statuses, so a thread that finished while its host was unreachable still notifies.
- The status doesn't say why, so the thread is then loaded (`Client::load_thread`, shared with its tab if it's open) for the approval, the answer or the error. If that fails there's no detail.
- One notification per thread, tagged `thread/<host>/<thread>` (pairing: `pairing/<device>`). It's taken back once the thread is on screen, its status changes again, or it's archived or removed. A toast stays 8 s.
- `desktop_notifications` off leaves the sound, and the toasts in the active window. `notification_sounds` off leaves the rest.

## System notifications

GPUI's (`cx.show_system_notification`). They need the app identity [`kune`](kune.md#app-identity) sets at startup.

- Windows: toasts, always silent, so only our sound plays.
- macOS: only from an app bundle (`scripts/bundle.ts`, or `scripts/dev.ts`, which makes one); the first one asks for permission. Posted without a sound.
- Linux: over D-Bus. The notification server may add its own sound, and notifications can't be taken back.

## Sounds

`assets/sounds/*.wav` (48 kHz stereo, 1.3–1.6 s), embedded by [`assets`](assets.md). `bun scripts/sounds.ts` synthesizes them: a mallet instrument, a few notes per sound, leveled by loudness (approval and pairing slightly louder). Change a sound there, not in the file.

`Player` plays them with `rodio` on its own thread, one after another; repeats of a sound that come in while it plays collapse, so several agents finishing at once make it once. Each plays at `settings.notification_volume()`, squared into the amplitude, so the default 50% is 12 dB down. The output device is only open while something plays. No device is logged and otherwise ignored.

## Not yet

- Do Not Disturb silences the system's notifications but not our sounds.
- Clicking a Windows notification left over after Kune quit does nothing.

## Dependencies

- `gpui`, `pulldown-cmark`, `tracing`
- `rodio` (`playback`, `hound` for WAV). On Linux it needs ALSA's headers to build (`libasound2-dev`).
- [`assets`](assets.md), [`client`](client.md), [`devices`](devices.md), [`protocol`](protocol.md), [`settings`](settings.md), [`ui`](ui.md), [`workspace`](workspace.md)
