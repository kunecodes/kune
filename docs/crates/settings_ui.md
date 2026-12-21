# settings_ui

The settings dialog: categories on the left, rows on the right, one search over all. It edits [`settings`](settings.md), shortcuts, the local host's agents and devices. It's apart from `settings`, which sits below `theme` and `ui` and can't render.

## Map

- `src/lib.rs`: `SettingsModal`, rendered by `AppShell` with its `settings_open`, sized as a fraction of the window between a minimum and maximum (`WIDTH`, `MIN_WIDTH`, …); `show_devices` and `ShowDeviceSettings`, which open it on Devices; `show_usage` and `OpenSettings`, on Providers.
- `src/categories.rs`: `GROUPS`, `Category`, `Item`, the shared rows, and the rows of Appearance, Notifications, Keyboard, Threads and Files.
- `src/view.rs`: `SettingsView`: sidebar, search, and `blocks`, which groups items into cards.
- `src/providers.rs`: Providers: `page`, made of `agents` and `usage` (the "Usage" card under it). `agents`: the "Agents" card listing every `Agent` (`agent_row`, `summary`), each with its on/off switch (`disabled_harnesses`) and expanding, animated by its `AgentFold`, onto its settings (`agent_settings`: account, version, binary, compaction). `SignInPanel` for the sign-in's code.
- `src/usage.rs`: `UsageMeters`, a bar per limit with its reset and forecast (the faint part is what will be used by the reset), for Providers' Usage section and the rail's card in [`app_shell`](app_shell.md); `usage_color`, how worried to look.
- `src/worktrees.rs`: Worktrees, and `TextSetting`, a text field saved as it's typed.
- `src/devices.rs`: Devices: this device's name, pairing, trust, and who may connect.

## How it works

**Items.** `Category::items` builds a list of `Item`s every render: a label, keywords and a closure drawing the row. `SettingsView::blocks` puts neighbours with the same `section` in one card; a `standalone` item heads the ones after it. The search (`Category::search`) runs over every category and matches its label, the item's label and keywords, not descriptions.

**Opening.** `ToggleSettings` is the shell's. `SettingsView` is kept by `use_keyed_state`, so the category, scroll and expanded agents survive closing; `set_open` only clears and focuses the search. `show_devices` and `show_usage` leave a `Requested` global that the view takes when it opens. The sidebar's host menu dispatches `ShowDeviceSettings` for it.

**Providers** acts on `Client::local` only. Its page isn't `blocks` of items: `SettingsView` renders `providers::page` with its `expanded` set. Search still goes through `providers::items`, a standalone `header_row` per agent over `settings_items`. Opening it calls `refresh`, and the rows follow `HarnessUpdated` through the host's store. What goes wrong comes back as the status's `error`, so failed requests are only logged, except a sign-in code's, which `SignInPanel` shows. The binary's path is the device's `harness_paths`, handed to the host by [`kune`](kune.md).

**Usage** comes with the agent's status (`HarnessStatus::usage`), forecast included; the [host](host.md#usage-and-its-forecast) works it out. It has its own section under the agents, with a `usage_row` per enabled agent that has limits (`with_limits`). Limits are shown as `UsageLimit::at` gives them, so one that has reset since it was checked reads as unused.

**Compaction.** `auto_compact_row` offers points that make sense for the agent (`compact_points`), and "Never" only where the CLI can turn it off. `idle_compact_row` is Claude Code's alone: only it says how long its cache lasts.

**Devices** shows [`devices`](devices.md)' state: `state` sorts a device into pairing, paired or other. Only one row is edited at a time (`RowEdit`). Accepting a request from another device is the shell's `approval_dialog`, not here.

## Changing things

**A setting's row**, once the field exists ([`settings`](settings.md)):

1. An `Item` in the category's function in `categories.rs` (or `worktrees.rs`, `providers.rs`), beside those in its section. Give it keywords users may search for, since the description isn't searched.
2. For on / off, `switch_row` with a getter and setter; it knows the default and resets by itself. Else `setting_row` with the control, whether it differs from the default, and the reset. Copy `time_format_row` for a `Select`, `notification_volume_row` for a `Slider`, `text_row` for text.
3. Nothing for the search or the reset dot.

A device setting isn't in `SyncedSettings`, so it can't use `switch_row`; see `location_row`.

**A category**: a `Category` variant, its arms in `label`, `icon` and `items`, and its place in `GROUPS`. With many rows, give it a file with an `items` function. A `dev_only` group shows in debug builds only.

**A shortcut** appears by itself once registered ([`keymap`](keymap.md)), as does a theme in `theme_row` ([`theme`](theme.md)).

**Something about agents**: `settings_items` in `providers.rs`; it shows both in an expanded agent and in search. The data is the host's `HarnessInfo` ([`protocol`](protocol.md)); see [`host`](host.md) for what fills it.

## Gotchas

- Labels are also element IDs (the reset dot, the switch), so they must be unique across the whole dialog: a search shows several categories at once.
- Row closures should read settings when they run, not when the item is built.
- A control inside a clickable row (`agent_row`'s Update and switch) sits in `keep_click`, which stops propagation, or the click also toggles the row. `ui::Button` doesn't stop it.
- Escape in a row's text field also closes the dialog, since `TextInput` passes it on.
- A paired device the account no longer has keeps its row (`removed_host_row`): Disconnect is its only way out.
- `NameForm` is keyed by the name, so a rename made elsewhere replaces what's shown.
- Changing a device setting doesn't repaint the dialog by itself.

## Tests

`cargo test -p settings_ui`: only the texts of the pairing errors, in `devices.rs`, and of the usage, in `usage.rs`. Check the rest in the app.
