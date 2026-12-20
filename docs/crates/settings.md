# settings

Two typed scopes as GPUI globals: `SyncedSettings` (`settings.json`, to be synced later) and `DeviceSettings` (`device.json`, never synced). Their fields and defaults are in the source.

- Read with `cx.settings()` / `cx.device_settings()`, change with `cx.update_settings(|s| …)`, react with `cx.observe_global`.
- Keep `SyncedSettings` flat: sync will merge last-write-wins per key.
- New keys need only a `Default`. Removed or unknown keys are dropped on the next save.
- A file that can't be parsed is never overwritten: defaults apply, and saving is skipped until it's valid.
- `settings.json` reloads live; `device.json` doesn't, and is saved debounced and on quit.
- Read `chat_font_size()`, `notification_volume()`, `branch_prefix()` and `worktree_files()` through their methods, which clamp or clean up.
- Tests use `init_in_memory` (`test-support`).
