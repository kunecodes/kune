# settings

User settings, split into two typed scopes, each with its own JSON file.

| Scope | Type | File | Synced |
| --- | --- | --- | --- |
| Synced | `SyncedSettings` | `paths::settings_file()` (`settings.json`) | Yes (later) |
| Device | `DeviceSettings` | `paths::device_settings_file()` (`device.json`) | Never |

## API

- `settings::init(cx)`: loads both files into GPUI globals, watches `settings.json`, and flushes pending device saves on quit. Call once at startup, before anything reads settings (`theme::init` does).
- The `Settings` trait (implemented for `App`; `Context<T>` derefs to it):
  - `cx.settings() -> &SyncedSettings`
  - `cx.device_settings() -> &DeviceSettings`
  - `cx.update_settings(|s| ...)`: applies the change and saves `settings.json` right away. No-op if nothing changed.
  - `cx.update_device_settings(|s| ...)`: applies the change and saves `device.json` 500ms after the last update, and on quit. No-op if nothing changed.
- To react to changes, use `cx.observe_global::<SyncedSettings>(...)` (or `DeviceSettings`). Changes also call `refresh_windows()`.
- `settings::ensure_settings_file(cx)`: writes `settings.json` with the current settings if it doesn't exist, so there's a file to open in an editor.
- `settings::VERSION`: the current schema version of both files.
- `settings::init_in_memory(synced, device, cx)` (`test-support` feature): sets both globals without loading, saving or watching any file. For tests in other crates.

```rust
use settings::Settings;

let theme = &cx.settings().theme;
cx.update_settings(|s| s.theme = "dark".into());
```

## Schema

Keys are snake_case. `#[serde(default)]` on each struct fills every missing key from that struct's `Default`, and unknown keys are ignored. Old and new files load as long as each value they do have is valid. `version` is there for future migrations.

`SyncedSettings`. Keep it close to flat key/value pairs, since sync merges it last-write-wins per key. Sync timestamps will live outside this file.

| Key | Type | Default |
| --- | --- | --- |
| `version` | `u32` | `VERSION` |
| `theme` | file stem in `assets/themes/` | `"dark"` |
| `keybindings` | action name → keystrokes, `null` unbinds; overrides only (see [`keymap`](keymap.md)) | `{}` |
| `default_harness` | harness ID new threads run (see [`workspace`](workspace.md)) | `"claude_code"` |
| `default_worktree` | whether new threads get their own git worktree | `false` (until the host has worktrees) |
| `starred_models` | model IDs the model picker lists first (see [`thread_view`](thread_view.md#model-picker)) | `[]` |
| `default_access` | the access new threads start with, as the protocol spells it (`"full_access"`); set to the last level picked (see [`thread_view`](thread_view.md#access)). `null` leaves it to the harness | `null` |
| `default_models` | harness ID → `ModelDefaults { model, effort, fast_mode }`: what that harness's new threads start with (effort as the protocol spells it, `"xhigh"`); set to the last ones picked (see [`thread_view`](thread_view.md#model-picker)). A harness without an entry uses its own defaults | `{}` |
| `text_generation_model` | `ModelRef { harness, model }` (harness ID, model ID): the model short text (titles, commit messages) is written with, picked in [settings_ui](settings_ui.md). `null` leaves it to the feature | `null` |
| `time_format` | `TimeFormat`: `"24h"` ("14:32") or `"12h"` ("2:32 PM"), how clock times read (a message's time in [`thread_view`](thread_view.md)) | `"24h"` |
| `chat_width` | `ChatWidth`: `"narrow"` (640px), `"medium"` (760px), `"wide"` (960px) or `"full"` (no max), the max width of a thread's column (see [`thread_view`](thread_view.md)); `ChatWidth::max_width()` gives it | `"medium"` |
| `chat_font_size` | `f32` px: the size of user and assistant messages in [`thread_view`](thread_view.md). Read it with `SyncedSettings::chat_font_size()`, which clamps it to `CHAT_FONT_SIZES` (10–24) | `14` |
| `generate_titles` | whether a new thread's title is written by the text generation model; off, it's the first message's first line (see [`thread_view`](thread_view.md)) | `true` |
| `send_key` | `SendKey`: `"enter"` (Enter sends, Shift+Enter adds a line) or `"mod_enter"` (Ctrl+Enter, Cmd+Enter on macOS, sends; Enter adds a line), in the thread composer | `"enter"` |
| `follow_up` | `FollowUp`: what a message sent while the agent works does in the thread composer: `"queue"` (waits for the turn to end), `"steer"` (goes into the running turn) or `"interrupt"` (stops the turn and goes next); see [`thread_view`](thread_view.md#follow-ups) | `"queue"` |
| `suggest_prompts` | whether the agent guesses the next message after each turn, shown in the empty thread composer (see [`thread_view`](thread_view.md#suggested-prompts)) | `true` |
| `expand_tool_calls` | whether tool calls and runs of them start open in the timeline | `false` |
| `show_reasoning` | whether the agent's reasoning has rows in the timeline | `true` |
| `show_elapsed_time` | whether the timeline says how long a running turn, a finished turn's work and tool calls took | `true` |
| `link_previews` | whether links in the agent's messages show their page's icon and title, fetched from its site (see [`link_preview`](link_preview.md)); off, nothing is fetched and they show as written | `true` |
| `show_project_icons` | whether the [`sidebar`](sidebar.md) shows the icon found in each project's folder; off, projects get the folder icon | `true` |
| `desktop_notifications` | whether [`notifications`](notifications.md) use the system's while the window isn't active | `true` |
| `notification_sounds` | whether notifications make a sound | `true` |
| `notification_volume` | how loud they are, in percent; read it through `settings.notification_volume()` (clamped to 5–100) | `50` |
| `notify_finished` | whether a thread that finishes notifies | `true` |
| `notify_needs_you` | whether a thread that asks for an approval, an answer or a secret notifies | `true` |
| `notify_failed` | whether a thread that fails notifies | `true` |

`DeviceSettings`. Things that differ between machines:

| Key | Type | Default |
| --- | --- | --- |
| `version` | `u32` | `VERSION` |
| `window` | `WindowState { mode, bounds, display }`, written by `platform` | none |
| `workbench` | `WorkbenchState { category, left_sidebar_open, right_sidebar_open, left_sidebar_width, right_sidebar_width, file_tree_open, file_tree_width, file_tree_show_hidden, right_tabs, right_active_tab }` (`Option<String>` category id / `Option<bool>` / `Option<f32>` logical px / `Option<Vec<String>>` right sidebar tab kind ids / `Option<usize>` index into them), written by `app_shell` | empty |
| `tabs` | `TabsState { open: Vec<SavedTab>, active: Option<usize> }`, written by [`workspace`](workspace.md). `SavedTab` is tagged by `type`: `{"type":"thread","thread_id":"…"}` `{"type":"draft","project_id":"…"}` or `{"type":"subagent","thread_id":"…","call_id":"…"}`, each with an optional `host_id` (left out for this device's own host and in tabs saved before there were others); kinds from a newer version load as `Unknown` | empty |
| `harness_paths` | harness ID → `PathBuf`: each harness's binary (`{"claude_code": "…/claude"}`); a harness without an entry looks it up on `PATH`. `harness_path(id) -> Option<&Path>` reads one. Set on the settings' Providers page; the app applies changes to the running host. Replaced `claude_path`, which is now ignored | `{}` |

`Rect` converts to and from `gpui::Bounds<Pixels>`.

## Behavior

- **Loading**: a missing file gives the defaults. If the file can't be read or parsed, the error is logged, the defaults are used, and that file is marked read-only for this session.
- **Broken files are never overwritten.** While a file is read-only, updates still apply in memory, but saving logs a warning and skips the write.
- **Saving**: writes `<file>.tmp`, fsyncs it, then renames it over the file, so a crash can't leave a half-written file. Output is pretty-printed JSON. Unknown keys are not preserved.
- **Watching**: `settings.json` is polled every 250ms (mtime and size), in release builds too. When it changes, the file is reloaded. A valid file replaces the settings (if they differ) and becomes writable again. A broken file is logged and the last good settings stay. A deleted file resets to defaults. The app's own saves trigger a reload too, but the reloaded settings equal the current ones, so nothing changes. `device.json` is not watched.

## Dependencies

- `gpui`
- [`paths`](paths.md)
- `serde`, `serde_json`, `tracing`
- dev: `tempfile`
- Feature `test-support`: `init_in_memory`.
