# settings_ui

The settings dialog: categories on the left, rows on the right, one search over all. It edits [`settings`](settings.md), shortcuts, the local host's agents, every host's projects, the account and devices. It's apart from `settings`, which sits below `theme` and `ui` and can't render.

## Map

- `src/lib.rs`: `SettingsModal`, rendered by `AppShell` with its `settings_open`, sized as a fraction of the window between a minimum and maximum (`WIDTH`, `MIN_WIDTH`, …); `show_devices` and `ShowDeviceSettings`, which open it on Devices; `show_usage` and `OpenSettings`, on Providers; `show_voice`, on Voice, for the shell's `SetUpDictation`.
- `src/categories.rs`: `GROUPS`, `Category`, `Item`, the shared rows, `font_size_row`, `choose_file` (the system's dialog), and the rows of Appearance, Notifications, Threads and Files.
- `src/keyboard.rs`: Keyboard: `items`, sorted by `GROUPS`, a `shortcut_row` each, and `ShortcutFold`, one row that opens onto several alike.
- `src/apps.rs`: Computer use: `items`, `device_switch_row`, `access_row` for each permission macOS doesn't give Kune yet (`missing`), and the apps that are blocked, with the `Picker` to add one. It lists apps with `computer_use::apps` itself, as they're this device's.
- `src/view.rs`: `SettingsView`: sidebar, search, and `blocks`, which groups items into cards.
- `src/providers.rs`: Providers: `page`, made of `agents` and `usage` (the "Usage" card under it). `agents`: the "Agents" card listing every `Agent` (`agent_row`, `summary`), each with its on/off switch (`set_harness_enabled`) and expanding, animated by its `AgentFold`, onto its settings (`agent_settings`: account, version, binary, compaction; only `models_row` for another provider's models in Claude Code). `SignInPanel` for the sign-in's code, also used by the [welcome screen](app_shell.md).
- `src/projects.rs`: Projects: the list of every host's (`items`, a `project_row` each) and a project's own page (`project_items`): `NameRow`, `IconRow`, `RemoveRow`. `HostHeading` has each host's "Add project". `remove_project` is also the [sidebar](sidebar.md)'s, and `removal_note` is for its dialog; `RemoveRow` has shorter words of its own.
- `src/project_secrets.rs`: the "Secrets" section of a project's page (`items`): `AddRow`, and a `SecretRow` per name to change its value or remove it.
- `src/folder_browser.rs`: `FolderBrowser`, the picker for every folder the app asks for, and `folder_browser_modal`; also the [sidebar](sidebar.md)'s, the [shell](app_shell.md)'s and the welcome screen's. `new` adds the folder as a project on its host, `choose` only hands it over. `pick_with_system` opens the system's picker instead, on this device only, as it can't see the others. `drop_folders` takes folders dropped on the browser, on this device only too: they're added or chosen at once, without the confirm button. `open_browser` and `open_browser_modal` are for rows without a view, which keep it in an `OpenBrowser`.
- `src/voice.rs`: Voice: the switch for the composer's button (`button_row`), the speech model's row (`model_row`) and the microphone's, which looks for microphones as long as it's shown (`Looking`). The last two are [`voice`](voice.md)'s state.
- `src/themes.rs`: Appearance's "Theme" section (`items`: the "New theme" menu, `gallery` with its `card`s, `broken_row`) and a custom theme's own page (`theme_items`).
- `src/terminal.rs`: Terminal, and `shells`, which finds the ones on this device to choose from.
- `src/worktrees.rs`: Worktrees, and `TextSetting`, a text field saved as it's typed.
- `src/account.rs`: Account: who's signed in (`profile_row`), signing in and out, and deleting the account (`DeleteRow`).
- `src/devices.rs`: Devices: this device's name, pairing, trust, and who may connect.
- `src/updates.rs`: Updates: the version card, channel and switch. `UpdateButton`, which asks before an update stops threads, is also the rail's ([`app_shell`](app_shell.md)).

## How it works

**Items.** `Category::items` builds a list of `Item`s every render: a label, keywords and a closure drawing the row. `SettingsView::blocks` puts neighbours with the same `section` in one card; a `standalone` item heads the ones after it, and `Item::on_open` makes the whole row a button, styled like `agent_row`. A `bleeds` item gets no padding from its card, for rows that open inside it (`ShortcutFold`). The search (`Category::search`) runs over every category and matches its label, the item's label and keywords, not descriptions. For Keyboard it takes `keyboard::shortcuts`, which has the folded ones on their own.

**Opening.** `ToggleSettings` is the shell's. `SettingsView` is kept by `use_keyed_state`, so the category, scroll and expanded agents survive closing; `set_open` only clears and focuses the search. `show_devices` and `show_usage` leave a `Requested` global that the view takes when it opens. The sidebar's host menu dispatches `ShowDeviceSettings` for it.

**Providers** acts on `Client::local` only. Its page isn't `blocks` of items: `SettingsView` renders `providers::page` with its `expanded` set. Search still goes through `providers::items`, a standalone `header_row` per agent over `settings_items`. Opening it calls `refresh`, and the rows follow `HarnessUpdated` through the host's store. What goes wrong comes back as the status's `error`, so failed requests are only logged, except a sign-in code's, which `SignInPanel` shows. The binary's path is the device's `harness_paths`, handed to the host by [`kune`](kune.md).

**Usage** comes with the agent's status (`HarnessStatus::usage`), forecast included; the [host](host.md#usage-and-its-forecast) works it out. It has its own section under the agents, with a `usage_row` per enabled agent that has limits (`with_limits`), drawn by [`usage`](usage.md)'s `UsageMeters`. Limits are shown as `UsageLimit::at` gives them, so one that has reset since it was checked reads as unused.

**Projects** lists them with a section per host, in the sidebar's order (`sidebar_projects`). A click, from a search too, goes through `show_project` and `Requested` to `SettingsView::page`, which replaces the list until it's cleared by `select` or the project is gone. The name and icon are the host's, so other devices see them too: `NameField` saves on enter or when left (`Client::rename_project`), `IconChange` sends the chosen file as `project_icon::read` shrinks it (`Client::set_project_icon`). `RemoveRow` asks before removing; an offline host's can't be removed. `remove_project` deletes the threads too (`Client::remove_project`) or keeps them for when the project is added again (`Client::hide_project`), depending on the setting `delete_threads_with_project`. A failure is only logged.

A project's secrets are listed from `Project::secrets`. Values are only ever sent (`Client::save_secret`), never shown. `AddForm` doesn't replace one that's there; its own row does.

**Themes** are [`theme`](theme.md)'s; this only shows and edits them. `show_theme` opens a custom theme's page the way `show_project` does a project's: both are a `Page`, kept in `SettingsView::page`. While it's open, `SettingsView::preview_theme` has the whole app show that theme, chosen or not. Only custom themes have a page, so "Customize" on a built-in one makes a copy. Deleting doesn't ask first: its toast has an Undo. "Ask an agent" dispatches `MakeTheme`, which is the [shell](app_shell.md)'s.

**Compaction.** `auto_compact_row` offers points that make sense for the agent (`compact_points`), and "Never" only where the CLI can turn it off. `idle_compact_row` is Claude Code's alone: only it says how long its cache lasts.

**Terminal.** The shell is a device setting (`TerminalShell`), handed to the host by [`kune`](kune.md); the [host](host.md#a-terminal) decides how each is started and what "Automatic" is, which `automatic` only describes. Linux distributions are listed by name, as the default one is often Docker's.

**Account** follows [`account`](account.md)'s `AccountState`, with its own rows for each state. The name and picture are read-only. `Account` does the work, so closing the dialog doesn't interrupt a deletion.

**Devices** is only a way to sign in without an account: `signed_out_page` replaces the cards, and a search finds `sign_in_row`. Signed in, it shows [`devices`](devices.md)' state: `state` sorts a device into pairing, paired or other. Only the rows under "Your devices" have an icon (`other_device_row`), dimmed while the device is offline. `DeviceRow` draws this device too (`this_device_row`, with the link's status in its description), so they share one `RowEdit` and only one row is edited at a time. "Can control this device" shows only once a device is approved. Accepting a request from another device is the shell's `approval_dialog`, not here.

## Changing things

**A setting's row**, once the field exists ([`settings`](settings.md)):

1. An `Item` in the category's function in `categories.rs` (or `worktrees.rs`, `providers.rs`), beside those in its section. Give it keywords users may search for, since the description isn't searched.
2. For on / off, `switch_row` with a getter and setter; it knows the default and resets by itself. Else `setting_row` with the control, whether it differs from the default, and the reset. Copy `time_format_row` for a `Select`, `notification_volume_row` for a `Slider`, `text_row` for text.
3. If it counts only while another setting is on, wrap it in `dependent_row`, which dims it and lets no click through.
4. Nothing for the search or the reset dot.

A device setting isn't in `SyncedSettings`, so it can't use `switch_row`; see `location_row`, `shell_row` and, for on / off, `device_switch_row` in `apps.rs`.

**A category**: a `Category` variant, its arms in `label`, `icon` and `items`, and its place in `GROUPS`. `is_beta` puts a "Beta" tag on its row in the list. With many rows, give it a file with an `items` function. A `dev_only` group shows in debug builds only.

**A project's setting**: an `Item` in `project_items` (`projects.rs`), in the "General" section or a new one, drawn with `project_setting` if the host keeps it. The search doesn't cover a project's page, only the list.

**A shortcut** appears by itself once registered ([`keymap`](keymap.md)); a new group also needs its place in `keyboard::GROUPS`, or it goes last. A theme appears by itself too, in `gallery` ([`theme`](theme.md)).

**Something about agents**: `settings_items` in `providers.rs`; it shows both in an expanded agent and in search. The data is the host's `HarnessInfo` ([`protocol`](protocol.md)); see [`host`](host.md) for what fills it.

## Gotchas

- Labels are also element IDs (the reset dot, the switch), so they must be unique across the whole dialog: a search shows several categories at once.
- The first item of a page needs a section: headings are all as high as the ones with a button, so the first card doesn't jump between pages.
- In a default-size window the sidebar just fits its groups, without the Developer one of debug builds. Another category or group makes it scroll, and it has no scrollbar.
- Row closures should read settings when they run, not when the item is built.
- A control inside a clickable row (`agent_row`'s Update and switch) sits in `keep_click`, which stops propagation, or the click also toggles the row. `ui::Button` doesn't stop it.
- Escape in a row's text field also closes the dialog, since `TextInput` passes it on.
- A paired device the account no longer has keeps its row (`removed_host_row`): Disconnect is its only way out.
- `SettingsView` observes every host's store and status (`observe_hosts`, again whenever `Hosts` changes) and `ProjectIcons`. Anything else a row shows needs an observer in `SettingsView::new`.
- A modal opened from the dialog has to be rendered inside it, as `HostHeading` and `LocationSelect` do their folder browser. Side by side, two open modals pull the focus from each other.
- `FolderBrowser` joins paths in the host's style: a backslash in one means Windows.
- Changing a device setting doesn't repaint the dialog by itself.

## Tests

`cargo test -p settings_ui` drops folders on the `FolderBrowser` (`tests/folder_browser.rs`). Check the rest in the app.
