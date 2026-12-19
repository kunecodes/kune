# settings_ui

The settings dialog. A separate crate because `settings` sits below `theme` and `ui`, so it can't render anything itself.

```
┌──────────────────┬──────────────────────────────────────────────┐
│ [⌕ Search     ×] │  Appearance                                × │
│                  │  Theme, text and layout                      │
│                  │                                              │
│ Interface        │  General                                     │
│ ◐ Appearance     │  ╭────────────────────────────────────────╮  │
│ ♪ Notifications  │  │ Theme                    [ Dark    ⇅ ] │  │
│ ⌨ Keyboard       │  │ Colors for the whole app               │  │
│ Agents           │  ├────────────────────────────────────────┤  │
│ ⏚ Providers      │  │ Time format              [ 24-hour ⇅ ] │  │
│ ◌ Chats          │  │ How times read, like a message's       │  │
│ ▤ Archived       │  ╰────────────────────────────────────────╯  │
│ Account          │                                              │
│ ▭ Devices        │  Chat                                        │
│ Developer        │  ╭────────────────────────────────────────╮  │
└──────────────────┴──────────────────────────────────────────────┘
```

## API

- `SettingsModal::new(id)` — builder: `.open(bool)` (default `true`), `.on_dismiss(|window, cx| ...)`, `.on_open_thread(|thread: ThreadRef, window, cx| ...)` (an archived thread's "Open": close the dialog and show the thread; without it there's no Open button). Controlled like `ui::Modal`: render it with `open` from your state and set that to `false` in `on_dismiss`, which the ×, an overlay click and escape call. It can sit anywhere in the tree.
- `ShowDeviceSettings`: an action (not handled here) for opening the dialog on Devices; `show_devices(cx)` makes the dialog show Devices, at once if it's open or else when it next opens. `app_shell` handles the action with it.

```rust
.child(
    SettingsModal::new("settings")
        .open(self.settings_open)
        .on_dismiss(move |_, cx| view.update(cx, |this, cx| this.close_settings(cx)).ok()),
)
```

## Layout

A `bare` `ui::Modal`, `XLarge` (960px) by 640px (both clamped to the window), split in two:

- Sidebar (232px, `surface`, border on the right, scrolls): a `Medium` clearable search input, then the categories under group headings (`XSmall` semibold muted). Category rows are 32px: a `Medium` icon (muted until selected) and the label in `text`; the selected row gets the `hover` background, others 60% of it on hover.
- Content (`bg`, 32px side padding): a header with the category's name (`XLarge` semibold) over its one-line `description()` (muted), a ghost × pinned in the top right corner, then the settings in cards. Scrolls with a `Scrollbar`; the header stays.
- Cards: a run of items sharing a `section` is one card (`surface`, border, 10px corners, rows 16px in, dividers between them) under that section's heading (`Small` semibold muted), 28px between cards. Items with no section make a card with no heading. A `standalone` item (a provider's header) is drawn bare as the heading of the card after it.
- Rows (`setting_layout`): at least 60px, 12px vertical padding; the label (medium weight) over a `Small` description that wraps, on the left; the control on the right. Selects, the model picker trigger and inputs are `CONTROL_WIDTH` (200px).
- Empty lists (`empty_state`: no providers, archived threads, devices) are one centered row in the card: the icon in a 36px `hover` circle, a title and a muted description.
- A setting that differs from its `SyncedSettings::default()` value shows a 6px `text` dot 4px after its label. Hovering it swaps the dot for the `reset` icon ("Reset to default" tooltip); clicking writes the default back. Both moves run on a spring (the same feel as `ui`'s toggles): the dot grows in or shrinks away, and the icon fades in while scaling up from 60% and turning back from 45°. The slot stays mounted while unmodified so a reset can animate out. A newly shown dialog starts settled.
- The state (`SettingsView`: search input, selected category, scroll) lives in element state under the modal's id, so it survives closing. Each time it opens the search is cleared and focused; the category stays.

## Search

- Case-insensitive substring match against the category name, each setting's label and its keywords.
- While searching, the header says "Search" over "N results for “query”", no category is highlighted, and the content lists the matches from every category under its icon and name (`Large` semibold), in that category's cards, 36px between categories. A category whose name matches shows all its settings.
- No matches: a muted search icon, "No settings match" and a hint.
- Clicking a category clears the search and shows that category.

## Categories

| Group | Category | Setting | Control | Writes |
| --- | --- | --- | --- | --- |
| Interface | Appearance | Theme | `Select` of `theme::builtin_names()`, labeled by each theme's `name` | `settings.theme` |
| Interface | Appearance | Time format | `Select`: "24-hour (14:32)" or "12-hour (2:32 PM)" | `settings.time_format` |
| Interface | Appearance | Chat width | `Select`: "Narrow", "Medium", "Wide", "Full width" | `settings.chat_width` |
| Interface | Appearance | Chat font size | `Select`: 12–18px, 20px (plus the saved size if it's off that list) | `settings.chat_font_size` |
| Interface | Appearance | Show project icons | `Switch` | `settings.show_project_icons` |
| Interface | Notifications | Desktop notifications | `Switch` | `settings.desktop_notifications` |
| Interface | Notifications | Sounds | `Switch` | `settings.notification_sounds` |
| Interface | Notifications | Volume | `Slider`, 5–100% in steps of 5, with the value next to it; letting go (or resetting) plays a sound at it (`notifications::preview`); disabled while Sounds is off | `settings.notification_volume` |
| Interface | Notifications | When a thread finishes | `Switch` | `settings.notify_finished` |
| Interface | Notifications | When a thread needs you | `Switch` | `settings.notify_needs_you` |
| Interface | Notifications | When a thread fails | `Switch` | `settings.notify_failed` |
| Interface | Keyboard | One per [`keymap`](keymap.md) command, under its group | `ui::ShortcutInput` | `settings.keybindings` via `keymap::set_keys` |
| Agents | Providers | Per harness: a header, Account, Version, and its binary | see [Providers](#providers) | `settings.device.harness_paths` |
| Agents | Chats | Text generation | `ModelPicker` (model only), see [Chats](#chats) | `settings.text_generation_model` |
| Agents | Chats | Generate thread titles | `Switch` | `settings.generate_titles` |
| Agents | Chats | Send messages with | `Select`: "Enter" or "Ctrl+Enter" ("Cmd+Enter" on macOS); the description says what adds a line | `settings.send_key` |
| Agents | Chats | While the agent works | `Select`: "Queue", "Steer", "Interrupt"; the description says what each does | `settings.follow_up` |
| Agents | Chats | Suggest next prompt | `Switch` | `settings.suggest_prompts` |
| Agents | Chats | Expand tool calls | `Switch` | `settings.expand_tool_calls` |
| Agents | Chats | Show reasoning | `Switch` | `settings.show_reasoning` |
| Agents | Chats | Show elapsed time | `Switch` | `settings.show_elapsed_time` |
| Agents | Chats | Show link titles | `Switch` | `settings.link_previews` |
| Agents | Archived | One per archived thread, under its project | "Unarchive" button, see [Archived](#archived) | `Client::archive_thread` |
| Account | Devices | This device, your devices, the devices that can control this one | see [Devices](#devices) | [`devices`](devices.md) |
| Developer | Files | Settings file | Open: `settings::ensure_settings_file` then `open_with_system` | — |
| Developer | Files | Data folder | Open: `open_with_system(paths::home_dir())` | — |

Appearance is split into sections: General (Theme, Time format), Chat (Chat width, Chat font size) and Sidebar (Show project icons). Notifications (see [`notifications`](notifications.md)): How (Desktop notifications, Sounds, Volume) and When (the rest). Chats: General (Text generation, Generate thread titles), Composer (Send messages with, While the agent works) and Timeline (Expand tool calls, Show reasoning, Show elapsed time, Show link titles).

Everything lives in `categories.rs`. To add a setting, add an `Item` to its category in `Category::items(cx)`: `Item::new(label, keywords, row)` (`.section(name)` puts it in that section's card), where `row` builds the whole row, usually with the `row(label, description, control)` helper, or `setting_row(label, description, modified, reset, control)` for a setting with a default (it adds the reset dot). A boolean setting is `switch_row(label, description, get, set, cx)`. Items built at runtime use `Item::build(label, keywords, row)` and `.in_section(Option<_>)`; consecutive items with the same `section` share one card. A new category is a `Category` variant (label, description, icon, items) listed in a `Group` in `GROUPS`.

### Keyboard

Built from `keymap::commands(cx)`, so a crate's commands show up here as soon as it registers them; nothing to add in this crate. Each row is the command's label (plus the reset dot while it differs from its default) over its description, with its shortcut as keycaps (`ShortcutInput`) on the right. A warning replaces the description: "Also used by …" (`warning`) for a conflict, "Not a valid shortcut" (`danger`) for an unparseable one from the file. Search also matches the description, action name, group, default keys, and "shortcut" / "keybinding" / "hotkey".

Groups with `dev_only: true` (Developer) show in debug builds only, in the sidebar and in search.

### Providers

In the Agents group, before Chats, with a plug. The coding agents the host offers (`HostStore::harnesses()`, built in `providers.rs`), from their `HarnessInfo` and its `status`, so the page re-renders as `HarnessUpdated`s arrive. Selecting the category, or opening the dialog on it, sends `RefreshHarnesses` for all of them. Before the host's first snapshot there's one row: "No providers".

Each harness has its own tab, in a segmented strip pinned under the page header (`surface`, border, 9px corners, 3px in, wrapping): 30px tall, the harness's mark, its name (medium weight, muted unless selected), and a 6px dot in the status pill's color (none for muted ones; a spinner while checking or busy); the selected tab has the `hover` background, the tooltip says the status and version. The pick lives in `SettingsView.provider` (`providers::selected` falls back to the first harness when it's gone) and resets the scroll. The page shows that harness's block only; search still lists every harness's rows.

```
 [✳ Claude Code ●] [◆ Fake ●]
 ────────────────────────────────────────────────────────────────
 ✳ Claude Code  ● Ready                                       ⟳
 ────────────────────────────────────────────────────────────────
 Account                                            [ Sign out ]
 you@example.com · Max 5×
 ────────────────────────────────────────────────────────────────
 Version                                              [ Update ]
 2.1.345 · 2.1.347 is out
 ────────────────────────────────────────────────────────────────
 Claude Code binary •                                [ Choose… ]
 ~/.local/bin/claude.exe
```

- Header (a `standalone` item, heading its card): the harness's mark (`Large`), its name (`Large` semibold), a status pill, and a small ghost refresh button ("Check again", loading while checking, disabled while busy) that refreshes that harness. 12px more above all but the first. The pill (a 6px dot and `XSmall` text on the color at 12%): "Signing in…", "Signing out…", "Updating…" (info); "Not installed" (muted); none until checked; "Not signed in", "Needs attention" (an error; warning); "Update available" (info); else "Ready" (success). The status's `error` shows under it in `danger`, with a `danger` icon.
- Account: "Install <name> to sign in" while not installed; signed in, the email, plan and organization joined with " · " (or "Signed in with <method>", or "Signed in"); "Not signed in" (`warning`); "Checking…" before the first check; else "Couldn't tell who's signed in". The control: "Sign in" (accent; disabled while not installed or busy), "Sign out" (loading while signing out; disabled while busy), or while signing in, a ghost "Cancel".
- While signing in, a panel under the Account row (`bg`, border, 8px corners, 14px padding): a spinner and "Opening the sign-in page…" until the page is known, then "Finish signing in in your browser." (and, for a page that shows a code, "If it didn't open, open the page and paste the code it shows here."), an outline "Open page" button (`open-new-tab`) that opens the URL, and for a code, a `Small` "Paste the code" input and an accent "Submit" (enter submits too; loading while sent). A refused code's message shows under it in `danger`. The input and message live in keyed state, gone with the panel.
- Version: "Not installed", "Updating to <latest>…", "Checking…", "<version> · <latest> is out", "<version> · Up to date" (once the latest is known), or just the version. An "Update" button while an update is available or running (loading while it runs).
- "<name> binary" (a device setting, since the app's own host runs it; only for a harness that runs a CLI, i.e. has a path or isn't available, so not the `FakeHarness`): the path the host found (with `~`), "<path> wasn't found" or "Not found on PATH" (`warning`). "Choose…" opens a file picker and saves the pick to `harness_paths` under the harness's ID; the reset dot shows while one is set and removes it. The app hands the change to the host (see [kune](kune.md)).
- Search finds the header by the harness's name and "provider", "agent", "cli", "status"; Account by "sign in", "log in", "login", "sign out", "email", "plan", "subscription"; Version by "update", "upgrade", "latest", "release"; the binary by "path", "location", "executable", "install".
- Request errors (a refused sign-in or update) are only logged: what went wrong in the host comes back as the status's `error`.

### Chats

In the Agents group, with a chat bubble. Text generation (the model Kune writes short text with, outside threads) is a [`ModelPicker`](model_picker.md) with `model_only` (no effort or fast mode) opening below, right-aligned, with its own trigger drawn like the theme's `Select` (180px, the harness's mark, the model's label, `chevrons-up-down`). Its harness is the saved one while the host offers it, else `settings.default_harness`; with nothing saved it shows the harness's default model and no reset dot. It's `switchable` over every installed harness, so any harness's model can be picked; the pick is saved with its harness (`ModelRef`). While no harness with models is known, the trigger is dimmed and says "No models available". The view re-renders when the [`HostStore`](client.md) changes, so the harnesses arriving fill it in.

### Archived

In the Agents group, after Chats, with the archive icon. The sidebar lists only active threads; archived ones are here (`archived.rs`), built from every host's [`HostStore`](client.md) so they come and go as threads are archived. Each project with archived threads is a section (its name, then " · {host}" for another host's), and each thread a row: its title over "<harness> · Updated 3 days ago" (`ui::relative_time_long`), with a ghost "Open" button (calls `on_open_thread`, the thread stays archived) and an "Unarchive" button that sends it back to the sidebar (a failure is only logged). The handler reaches the rows through `Category::items` / `search`. Search finds a thread by its title, its project's name, and "archive", "unarchive", "restore", "thread". With none: one row, "No archived threads".

### Devices

The Account group's only category, with the devices icon (`devices.rs`). Built from the [`Devices`](devices.md) global, which the view observes; without it (its `init` failed) one row says devices aren't available. Three sections:

- **This device**
  - Name: while signed in, an input (180px) with the account's name for it; Enter saves it through `Devices::rename` and the relay brings the new name back. The input is keyed by the name, so it resets when the name changes. Signed out, the name as muted text. The description is the platform and "How your other devices see this one".
  - Allow other devices to connect: a `Switch` for `set_accept_incoming` (off by default).
  - Status, from the link: "Sign in to use your other devices", "Connecting…", "Can't reach Kune · Retrying…" (`warning`), "Connected to Kune" (`success`), "Your session ended · Sign in again" (`warning`), "This device was removed from your account · Sign in again" (`danger`), "Update Kune to use your devices" (`warning`).
- **Your devices**: the account's others, as the relay says. While signed in with none: "No other devices". Each row has a dot (filled `success` online, hollow offline), the name, a description and a button, then a ghost `⋯` (`menu-dots`) menu: Rename, and Remove from account (destructive). The description and button depend on the state:
  - Pairing: "Asking Gaming PC…", then "Approve on Gaming PC · 482 913" (`info`), with a ghost Cancel.
  - Pairing failed: what the refusal or dial error means, naming the device, like "Gaming PC declined" or "Nobody answered on Gaming PC" (`danger`), with Try again.
  - Paired: "Paired · Online" or "Paired · Last seen 5 minutes ago", with Disconnect (`forget`). If the account's key for it isn't the pinned one: "Gaming PC's identity changed. Disconnect and connect again" (`warning`).
  - Otherwise: the platform and "Online", "Last seen …" or "Remote access off", with Connect (`pair`), enabled only while the link is ready and the device is online and accepts connections.
  - A paired device the account no longer has (once the relay is ready) still gets a row: "Removed from your account" (`warning`) with Disconnect, its only way out.
  - Rename turns the row into an input (focused; Enter or Save saves, Cancel cancels; escape cancels too, and goes on to close the dialog). Remove asks in the row first: "Remove Gaming PC from your account?", "It's signed out, and every device stops trusting it", Cancel / Remove (destructive). One row at a time, in element state.
- **Can control this device**: the trusted controllers, each with the platform and "Last connected 2 hours ago" (or "Approved …") and Revoke. With none: "No devices yet".

Search finds the rows by "devices", the names, and words like "remote", "pair", "connect", "revoke", "rename".

Approving a device that asks to pair is [`app_shell`](app_shell.md)'s dialog, shown wherever the user is.

## Dependencies

- `gpui`
- [`client`](client.md), [`devices`](devices.md), [`keymap`](keymap.md), [`model_picker`](model_picker.md), [`paths`](paths.md), [`protocol`](protocol.md), [`remote`](remote.md), [`settings`](settings.md), [`theme`](theme.md), [`ui`](ui.md), `tracing`
