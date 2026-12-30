# settings

The user's settings, as two typed GPUI globals:

- `SyncedSettings`, in `settings.json`: preferences, to be synced between devices later. The user may edit the file.
- `DeviceSettings`, in `device.json`: what only makes sense on this device (window, layout, open tabs, paths). Never synced.

The dialog is [`settings_ui`](settings_ui.md), a crate of its own because `theme` and `ui` depend on this one.

## Map

- `src/lib.rs`: the `Settings` trait on `App` (`settings`, `device_settings`, `update_settings`, `update_device_settings`), `init`, saving, `watch` and `reload_settings`.
- `src/synced.rs`: `SyncedSettings`, its `Default`, and its enums and structs (`ChatWidth`, `SendKey`, `ModelRef`, …).
- `src/device.rs`: `DeviceSettings` and its parts: `WindowState`, `WorkbenchState` with `SavedFile` and `SavedTerminal`, `TabsState` and `SavedTab`, `WorktreeLocation`, `TerminalShell`, `BlockedApp`.
- `src/file.rs`: `load` and the atomic `save`, exported as `save_json` and also used for drafts (`crates/thread_view/src/drafts.rs`) and unsaved edits (`crates/file_view/src/unsaved.rs`).

## How it works

- Both updates take a closure and do nothing if the value didn't change.
- `update_settings` saves at once and refreshes every window, so a view reading `cx.settings()` in `render` needs nothing more. React outside `render` with `cx.observe_global::<SyncedSettings>`.
- `update_device_settings` saves debounced, and on quit: it runs on every resize and tab change. `flush` saves at once, before an update's new process reads the file. It only notifies `observe_global::<DeviceSettings>`, and refreshes no window.
- `watch` polls `settings.json` and `reload_settings` applies edits live, in release builds too. `device.json` isn't watched.
- A file that can't be parsed is never overwritten. At startup, defaults apply and changes stay in memory; on a live reload, the last good settings stay. Saving resumes once the file is valid. One bad value, like an enum variant from a newer version, makes the whole file invalid.
- A deleted `settings.json` means defaults.

**Who reads what**: mostly the crate it's named after. Those that go elsewhere:

- The host doesn't depend on this crate. `crates/kune/src/local_host.rs` passes `harness_paths`, `terminal_shell`, worktree settings, `auto_compact`, `idle_compact`, `computer_use` and the agents that are off (`harnesses_off`) at startup, and observes both globals to pass on changes.
- `default_harness` and `default_worktree` are used by [`workspace`](workspace.md) for new threads; the models, access and most chat settings by `crates/thread_view/src/thread_view.rs`.
- `disabled_harnesses` and, for those in `OFF_BY_DEFAULT` (Grok and Ollama), `enabled_harnesses`, both read through `harness_enabled`, only hide an agent from the UI's choices (`thread_view`'s pickers, `draft_harness`, text generation, the updates notice). The host uses it only for the [`mcp`](mcp.md) tools, which don't offer such an agent for new threads; the threads it has still run.
- The `sidebar_*` keys are set from the sidebar's own menus, and `starred_models` from the model picker, not in the dialog.
- `theme`, `match_system`, `light_theme` and `dark_theme` are [`theme`](theme.md)'s: set them through its `select` and `set_match_system`.
- `show_rail_usage` is read by [`app_shell`](app_shell.md)'s rail, and `close_empty_right_sidebar` by its `Workbench`.
- `auto_cleanup`, `cleanup_days` and the device's `kept_threads` are for the [sidebar](sidebar.md)'s cleanup.
- `welcomed` (device) keeps [`app_shell`](app_shell.md)'s welcome screen from showing again.
- `computer_use` (device) lets agents use this device's apps. Off by default and never synced: a yes on one device mustn't open another. `computer_use_asks`, `computer_use_types` and `blocked_apps` limit it, and go to the host with it.
- `dictation` (device) shows the microphone button in [`thread_view`](thread_view.md#dictating)'s composer.
- `microphone` (device) is the one [`voice`](voice.md) listens to, `None` for the system's. It keeps the name for when it isn't connected.
- `update_channel` (device) is for the [updater](updater.md). Its default is the channel the build came from, which `init` is told, so `UpdateChannel::default()` isn't always Stable.
- `window` belongs to [`platform`](platform.md), `workbench` to [`app_shell`](app_shell.md), `tabs` to [`workspace`](workspace.md).

## Changing things

**A synced setting:**

1. A field in `SyncedSettings` and its value in the `Default` impl. No migration: missing keys take the default, unknown ones are dropped on the next save. Enums need `rename_all = "snake_case"`.
2. A row in the dialog ([`settings_ui`](settings_ui.md)), with search keywords.
3. The reader: `cx.settings().field`. If the host needs it, pass it through `local_host.rs`: in the `HostConfig` at startup, and a `Host` setter called from its observer.

**A device setting**: the same with `DeviceSettings`. A view showing it must observe the global to follow changes.

## Gotchas

- Keep `SyncedSettings` flat: sync will merge last-write-wins per key.
- Read `chat_font_size()`, `terminal_font_size()`, `notification_volume()`, `branch_prefix()`, `worktree_files()` and `cleanup_after()` through their methods, which clamp or clean up what a user may have typed in the file.
- Renaming a key or an enum variant loses the user's value, or makes their file invalid. Use `serde(alias)`.
- `SavedTab::Unknown` takes in tab kinds from newer versions, so going back a version doesn't lose `device.json`.
- `init` must run before anything that reads settings, `theme` included.

## Tests

`cargo test -p settings`, in `src/lib.rs`. Other crates' tests call `init_in_memory` (feature `test-support`), which touches no files.
