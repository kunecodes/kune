# settings_ui

The settings dialog. A separate crate because `settings` sits below `theme` and `ui`, so it can't render anything itself.

```
┌────────────────┬─────────────────────────────────────────────┐
│ [⌕ Search   ×] │  Appearance                               × │
│                │                                             │
│ General        │  Theme                       [ Dark    ⇅ ]  │
│ ☺ Account      │  Colors for the whole app                   │
│ Interface      │                                             │
│ ◐ Appearance   │                                             │
│ ⌨ Keyboard     │                                             │
│ Agents         │                                             │
│ ⏚ Providers    │                                             │
│ ◌ Chats        │                                             │
│ ▤ Archived     │                                             │
│ Developer      │                                             │
│ ▢ Files        │                                             │
└────────────────┴─────────────────────────────────────────────┘
```

## API

- `SettingsModal::new(id)` — builder: `.open(bool)` (default `true`), `.on_dismiss(|window, cx| ...)`, `.on_open_thread(|thread_id, window, cx| ...)` (an archived thread's "Open": close the dialog and show the thread; without it there's no Open button). Controlled like `ui::Modal`: render it with `open` from your state and set that to `false` in `on_dismiss`, which the ×, an overlay click and escape call. It can sit anywhere in the tree.

```rust
.child(
    SettingsModal::new("settings")
        .open(self.settings_open)
        .on_dismiss(move |_, cx| view.update(cx, |this, cx| this.close_settings(cx)).ok()),
)
```

## Layout

A `bare` `ui::Modal`, `XLarge` (880px) by 560px, split in two. Sized like the app's own sidebar rather than a page:

- Sidebar (200px, `surface`, border on the right, scrolls): a `Small` clearable search input, then the categories under group headings (`XSmall` medium muted, like the app sidebar's "Projects"). Category rows are 28px with 1px between them: `Small` icon and `Small` label, both muted until selected; the selected row gets the `hover` background, others 60% of it on hover.
- Content (`bg`): a 48px borderless header with the title (`Large` semibold, 28px in) and a small ghost ×, then the settings as flat rows split by dividers, with 28px side padding. A run of items sharing a `section` starts with that heading (`Small` semibold muted, 20px above unless first) instead of a divider. Rows: 10px vertical padding, label (13px) over a muted `Small` description on the left, control on the right (default-size selects and buttons). Scrolls with a `Scrollbar`.
- A setting that differs from its `SyncedSettings::default()` value shows a 6px `text` dot 4px after its label. Hovering it swaps the dot for the `reset` icon ("Reset to default" tooltip); clicking writes the default back. Both moves run on a spring (the same feel as `ui`'s toggles): the dot grows in or shrinks away, and the icon fades in while scaling up from 60% and turning back from 45°. The slot stays mounted while unmodified so a reset can animate out. A newly shown dialog starts settled.
- The state (`SettingsView`: search input, selected category, scroll) lives in element state under the modal's id, so it survives closing. Each time it opens the search is cleared and focused; the category stays.

## Search

- Case-insensitive substring match against the category name, each setting's label and its keywords.
- While searching, the header says "Search results", no category is highlighted, and the content lists the matches from every category under its name (`Small` semibold muted), 20px between categories. A category whose name matches shows all its settings.
- No matches: a muted search icon and "No settings match" (`Small`).
- Clicking a category clears the search and shows that category.

## Categories

| Group | Category | Setting | Control | Writes |
| --- | --- | --- | --- | --- |
| General | Account | Kune account; Devices while signed in | see [Account](#account) | — |
| Interface | Appearance | Theme | `Select` of `theme::builtin_names()`, labeled by each theme's `name` | `settings.theme` |
| Interface | Appearance | Time format | `Select`: "24-hour (14:32)" or "12-hour (2:32 PM)" | `settings.time_format` |
| Interface | Appearance | Chat width | `Select`: "Narrow", "Medium", "Wide", "Full width" | `settings.chat_width` |
| Interface | Appearance | Chat font size | `Select`: 12–18px, 20px (plus the saved size if it's off that list) | `settings.chat_font_size` |
| Interface | Appearance | Show project icons | `Switch` | `settings.show_project_icons` |
| Interface | Keyboard | One per [`keymap`](keymap.md) command, under its group | `ui::ShortcutInput` | `settings.keybindings` via `keymap::set_keys` |
| Agents | Providers | Per harness: a header, Account, Version, and its binary | see [Providers](#providers) | `settings.device.harness_paths` |
| Agents | Chats | Text generation | `ModelPicker` (model only), see [Chats](#chats) | `settings.text_generation_model` |
| Agents | Chats | Generate thread titles | `Switch` | `settings.generate_titles` |
| Agents | Chats | Send messages with | `Select`: "Enter" or "Ctrl+Enter" ("Cmd+Enter" on macOS); the description says what adds a line | `settings.send_key` |
| Agents | Chats | Expand tool calls | `Switch` | `settings.expand_tool_calls` |
| Agents | Chats | Show reasoning | `Switch` | `settings.show_reasoning` |
| Agents | Chats | Show elapsed time | `Switch` | `settings.show_elapsed_time` |
| Agents | Archived | One per archived thread, under its project | "Unarchive" button, see [Archived](#archived) | `Client::archive_thread` |
| Developer | Files | Settings file | Open: `settings::ensure_settings_file` then `open_with_system` | — |
| Developer | Files | Data folder | Open: `open_with_system(paths::home_dir())` | — |

Appearance is split into sections: General (Theme, Time format), Chat (Chat width, Chat font size) and Sidebar (Show project icons). Chats: General (Text generation, Generate thread titles), Composer (Send messages with) and Timeline (Expand tool calls, Show reasoning, Show elapsed time).

Everything lives in `categories.rs`. To add a setting, add an `Item` to its category in `Category::items(cx)`: `Item::new(label, keywords, row)` (`.section(name)` puts it under a subheading), where `row` builds the whole row, usually with the `row(label, description, control)` helper, or `setting_row(label, description, modified, reset, control)` for a setting with a default (it adds the reset dot). A boolean setting is `switch_row(label, description, get, set, cx)`. Items can also be built at runtime (`label`, `keywords`, `section`, `row: Rc<dyn Fn>`); consecutive items with the same `section` get one subheading. A new category is a `Category` variant (label, icon, items) listed in a `Group` in `GROUPS`.

### Account

The Kune [account](account.md) (`account.rs`), first in the sidebar with the `user` icon. The view observes `Account`, so it follows sign-in and sign-out.

```
 (A) Ada Lovelace                                   [ Sign out ]
     ada@example.com
 Devices
 [▭] Desk PC                                                 ⋯
     This device · Windows · v0.1.0
 ────────────────────────────────────────────────────────────────
 [▭] MacBook                                                 ⋯
     macOS · v0.1.0 · Active 3 hours ago
```

- Kune account: signed in, the avatar (36px), name and email, and "Sign out". Signed out, "Not signed in" (or the last error, in `danger`) and an accent "Sign in"; while signing in, "Finish signing in in your browser" and a ghost "Cancel". The buttons dispatch the account's actions.
- Remote access (signed in only): a `Switch` for the device setting `remote_access`. The description:
  - Off: "Let your other devices run agents on this computer".
  - On: "On · Your other devices can ask to connect", "On · In use by <names>" (connected clients), "On · Connecting…", or "On · Offline, retrying (<error>)" (`warning`).

  The view observes [`Remote`](remote.md).
- Devices (signed in only, under a "Devices" heading): `Account::devices`, fetched when the list is first shown and whenever the signed-in user changes. A spinner and "Loading devices…" until it's back; a failure shows its message (`danger`) and "Try again". Each row: a 36px `monitor` tile (`surface`, border, 8px corners), the name over "This device" (for this one), the platform, `v<version>`, and for others "Online" or "Active <n> <unit>s ago" from `last_seen_at`. A paired host (its projects in the sidebar) adds "In your sidebar"; a device that may use this computer adds "Can use this computer". An online device gets a 10px `success` dot (2px `bg` ring) on its tile's corner. Presence comes live from `Remote::presence`, else from the list. A spinner shows while connecting to it. A ghost `menu-dots` button opens:
  - Connect (`plug`; other devices that are online and accepting, and not paired yet).
  - Stop using (`plug`, "Its projects leave the sidebar"; paired hosts): `Remote::forget_host`.
  - Remove access (`lock`, "It can no longer use this computer"; devices that may use this one).
  - Rename.
  - Sign out (destructive).
  - Connect runs `Remote::connect`. If the host asks its user, a persistent toast says "Allow this device on <name>" with the code to compare. Then "Connected to <host>" ("Its projects are in the sidebar now.") or "Couldn't connect to <name>" with the reason.
  - Rename swaps the name for a `Small` input (100 characters max) with the name selected. Enter or leaving it saves; escape cancels without closing the dialog. The new name shows at once and goes back, with an error toast, if the server refuses it.
  - Sign out on this device is the account's `SignOut`. On another, the row goes at once and a "Signed out <name>" toast follows; on failure an error toast and the list reloads.
  - The list lives in keyed state (`DevicesView`), so leaving the category drops it and coming back fetches again.
- Search finds the account by "sign in", "log in", "login", "sign out", "email", "github", "profile"; remote access by "remote", "relay", "connect", "pair", "access", "other devices"; the devices by "device", "computer", "machine", "rename", "sign out", "remove", "revoke".

### Keyboard

Built from `keymap::commands(cx)`, so a crate's commands show up here as soon as it registers them; nothing to add in this crate. Each row is the command's label (plus the reset dot while it differs from its default) over its description, with its shortcut as keycaps (`ShortcutInput`) on the right. A warning replaces the description: "Also used by …" (`warning`) for a conflict, "Not a valid shortcut" (`danger`) for an unparseable one from the file. Search also matches the description, action name, group, default keys, and "shortcut" / "keybinding" / "hotkey".

Groups with `dev_only: true` (Developer) show in debug builds only, in the sidebar and in search.

### Providers

In the Agents group, before Chats, with a plug. The coding agents the host offers (`HostStore::harnesses()`, built in `providers.rs`), from their `HarnessInfo` and its `status`, so the page re-renders as `HarnessUpdated`s arrive. Selecting the category, or opening the dialog on it, sends `RefreshHarnesses` for all of them. Before the host's first snapshot there's one row: "No providers".

Each harness has its own tab, in a strip pinned under the page header (wrapping, bottom border): 28px tall, the harness's mark, its name (`Small`, muted unless selected), and a 6px dot in the status pill's color (none for muted ones; a spinner while checking or busy); the selected tab has the `hover` background, the tooltip says the status and version. The pick lives in `SettingsView.provider` (`providers::selected` falls back to the first harness when it's gone) and resets the scroll. The page shows that harness's block only; search still lists every harness's rows.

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

- Header: the harness's mark (`Medium`), its name (`Large` semibold), a status pill, and a small ghost refresh button ("Check again", loading while checking, disabled while busy) that refreshes that harness. 6px above the first, 16px above the others. The pill (a 6px dot and `XSmall` text on the color at 12%): "Signing in…", "Signing out…", "Updating…" (info); "Not installed" (muted); none until checked; "Not signed in", "Needs attention" (an error; warning); "Update available" (info); else "Ready" (success). The status's `error` shows under it in `danger`, with a `danger` icon.
- Account: "Install <name> to sign in" while not installed; signed in, the email, plan and organization joined with " · " (or "Signed in with <method>", or "Signed in"); "Not signed in" (`warning`); "Checking…" before the first check; else "Couldn't tell who's signed in". The control: "Sign in" (accent; disabled while not installed or busy), "Sign out" (loading while signing out; disabled while busy), or while signing in, a ghost "Cancel".
- While signing in, a panel under the Account row (`surface`, border, 8px corners, 12px padding): a spinner and "Opening the sign-in page…" until the page is known, then "Finish signing in in your browser." (and, for a page that shows a code, "If it didn't open, open the page and paste the code it shows here."), an outline "Open page" button (`open-new-tab`) that opens the URL, and for a code, a `Small` "Paste the code" input and an accent "Submit" (enter submits too; loading while sent). A refused code's message shows under it in `danger`. The input and message live in keyed state, gone with the panel.
- Version: "Not installed", "Updating to <latest>…", "Checking…", "<version> · <latest> is out", "<version> · Up to date" (once the latest is known), or just the version. An "Update" button while an update is available or running (loading while it runs).
- "<name> binary" (a device setting, since the app's own host runs it; only for a harness that runs a CLI, i.e. has a path or isn't available, so not the `FakeHarness`): the path the host found (with `~`), "<path> wasn't found" or "Not found on PATH" (`warning`). "Choose…" opens a file picker and saves the pick to `harness_paths` under the harness's ID; the reset dot shows while one is set and removes it. The app hands the change to the host (see [kune](kune.md)).
- Search finds the header by the harness's name and "provider", "agent", "cli", "status"; Account by "sign in", "log in", "login", "sign out", "email", "plan", "subscription"; Version by "update", "upgrade", "latest", "release"; the binary by "path", "location", "executable", "install".
- Request errors (a refused sign-in or update) are only logged: what went wrong in the host comes back as the status's `error`.

### Chats

In the Agents group, with a chat bubble. Text generation (the model Kune writes short text with, outside threads) is a [`ModelPicker`](model_picker.md) with `model_only` (no effort or fast mode) opening below, right-aligned, with its own trigger drawn like the theme's `Select` (180px, the harness's mark, the model's label, `chevrons-up-down`). Its harness is the saved one while the host offers it, else `settings.default_harness`; with nothing saved it shows the harness's default model and no reset dot. It's `switchable` over every installed harness, so any harness's model can be picked; the pick is saved with its harness (`ModelRef`). While no harness with models is known, the trigger is dimmed and says "No models available". The view re-renders when the [`HostStore`](client.md) changes, so the harnesses arriving fill it in.

### Archived

In the Agents group, after Chats, with the archive icon. The sidebar lists only active threads; archived ones are here (`archived.rs`), built from the [`HostStore`](client.md) so they come and go as threads are archived. Each project with archived threads is a section (its name), and each thread a row: its title over "<harness> · Updated 3 days ago" (`ui::relative_time_long`), with a ghost "Open" button (calls `on_open_thread`, the thread stays archived) and an "Unarchive" button that sends it back to the sidebar (a failure is only logged). The handler reaches the rows through `Category::items` / `search`. Search finds a thread by its title, its project's name, and "archive", "unarchive", "restore", "thread". With none: one row, "No archived threads".

## Dependencies

- `gpui`
- [`account`](account.md), [`client`](client.md), [`relay`](relay.md), [`remote`](remote.md), [`keymap`](keymap.md), [`model_picker`](model_picker.md), [`paths`](paths.md), [`protocol`](protocol.md), [`settings`](settings.md), [`theme`](theme.md), [`ui`](ui.md), `tracing`
