# app_shell

The window's layout and the actions that work wherever focus is. `AppShell` is the root view: it owns the sidebar, the workbench, the welcome screen, the `Notifier` and the dialogs, and creates the global [`Workspace`](workspace.md).

## Map

- `src/lib.rs`: the shell's actions, and `init`, which registers them as [`keymap`](keymap.md) commands in the `AppShell` context.
- `src/app_shell.rs`: `AppShell`: an `on_action` handler per action, `on_notification`, and `render`, which stacks top bar, rail, workbench, palette, settings, pairing dialog and toasts.
- `src/top_bar.rs`: `top_bar`: the title bar with the toggles, back / forward and the workspace's `TabBar`.
- `src/rail.rs`: `rail`: a button per `Category`, the update button, the agents' usage (`usage_rings`), and the account menu.
- `src/update.rs`: `update_button` and its card, and the toasts about updates.
- `src/transition.rs`: `Transition`: the animation of a restart and of the welcome's end. `still_mark`: where its mark rests.
- `src/category.rs`: `Category`, what the rail switches between. Only `Threads` exists.
- `src/workbench.rs`: `Workbench`: left sidebar, center, right sidebar and file tree, with their widths and open state.
- `src/layout.rs`: `Layout::fit`: which of those panels fit in the window, and how wide.
- `src/right_sidebar.rs`: `RightSidebar`, its tabs, strip and drag and drop. `src/right_sidebar/panel.rs`: `PanelKind`, what a tab can be.
- `src/file_tree.rs`: `FileTree`, its search, menus and inline edits.
- `src/welcome.rs`: `Welcome`, the first run's screen: its `Phase`s, `agents_step` with an `agent_row` by `Readiness`, `offered` (the agents listed: those that are on, or any that's ready if none of them is), `install` (each agent's install command), `projects_step` with its `folder_row`s, `start`. `src/welcome/mark.rs`: `Mark`, which moves and fills on springs.
- `src/connection.rs`: `ConnectionToast`. `src/approval.rs`: `approval_dialog`, for a device asking to pair.

The sidebar itself is in [`sidebar`](sidebar.md), the center in [`workspace`](workspace.md) and [`thread_view`](thread_view.md), the settings dialog in [`settings_ui`](settings_ui.md).

## How it works

**Actions.** Buttons and menus dispatch an action; it bubbles from the focused element up to `AppShell`, whose handler calls `Workspace::global`, the `Workbench`, or sets a flag like `settings_open`. A view closer to the focus can take it first: `RightSidebar` handles `CloseTab` for its own tabs. `NewThread` uses `Sidebar::selected_project`. `AddProject` opens [`settings_ui`](settings_ui.md)'s `FolderBrowser` for this device, closing the settings and the sidebar's own browser first, or is the welcome screen's `choose_folder` while that's up. Six handled actions come from other crates: `settings_ui::ShowDeviceSettings` (the sidebar's host menu), `settings_ui::OpenSettings` (a usage ring), `settings_ui::MakeTheme` (a draft asking an agent for a theme, in a project on this device, as the themes folder is here), `thread_view::AddFirstProject` (the composer's button without projects, the same as `AddProject`), `thread_view::SetUpDictation` (the mic button without a speech model, opens the settings on Voice) and `thread_view::CycleAccess`, passed to the active tab's view when focus is outside it.

**Opening a thread** always ends in `Workspace::open_thread`. From here: `on_notification` (a notification or its toast, through `NotifierEvent::Activated`), which closes the settings, opens the thread and focuses it.

**State.** `Workbench::save` and `RightSidebar::save` write to `workbench` in `device.json` (`WorkbenchState` in `crates/settings/src/device.rs`). `Workbench::new` and `RightSidebar::new` restore it. A maximized right sidebar takes the center's place, and isn't saved.

**Narrow windows.** The center keeps `CENTER_MIN`. `Workbench::layout` gives `Layout::fit` the open panels: short of room they first shrink toward their `min`, then hide, starting with the one opened longest ago (`Workbench::recent`). A hidden panel is still open: its state and saved width stay, and it comes back when there's room. So what's on screen is `Workbench::shows`, not the open flags; the top bar's buttons and `Workbench::toggle` go by it, and toggling a hidden panel brings it forward, hiding others instead. Dragging one panel saves the others at the widths they're drawn at (`Workbench::resize`).

**Right sidebar.** `open`, `activate`, `close` and `move_tab` change a list of `PanelTab`s. A tab is a [terminal](terminal.md), a [file](file_view.md), the [history](git_history.md), the [changes](git_history.md) or [a page an agent made](html_page.md), which isn't saved. `active_terminal` makes a tab's `TerminalView` when the tab is first shown, in its `TerminalPlace` if it had a shell before a restart, or else in the folder of the workspace's active tab at that time (`Workspace::active_files`), or this device's home folder; it stays there when another tab becomes active. Tabs in the background keep running. `open_file` goes to the tab that has the file, or makes one, and `active_file_view` makes its `FileView` when it's first shown. `active_history` makes a `HistoryView`, and passes its events on: a `Mention`, or an `Ask`, for which `Workbench` starts a new chat. `active_changes` does the same with a `ChangesView`, whose only event is a `Mention`. `ToggleChanges` and `ToggleHistory` (`toggle_tab`) go to a tab of that kind, or hide the sidebar from inside one; `NewTerminal` always opens a new one. When the last tab closes, `change_tabs` emits `Emptied`, on which `Workbench::close_empty_right_sidebar` hides the sidebar, unless the setting `close_empty_right_sidebar` is off. It can still be opened empty. `PanelKind::keys` has the shortcuts that the + menu and `empty_state` show. The file tree is the separate panel right of it.

Closing a tab goes through `close_all`. Files with unsaved edits (`Unsaved` in [`file_view`](file_view.md)) go into `closing`, and `close_dialog` asks about them one by one: `save_and_close` waits for `FileViewEvent::Saved`, `discard_and_close` drops the edits, and `keep_open` ends it all. Quitting doesn't ask, as unsaved edits come back. Renaming in the file tree takes tabs and edits along (`file_moved`).

`activate`, which every file that's opened goes through, puts the file first in `recent_files` of `WorkbenchState`, which the [palette](command_palette.md) lists. `file_moved` renames it there too.

After a restart each terminal gets a new shell in the folder the last one was in (`TerminalPlace`: device, `FileRoot` and folder, saved in `right_terminals`), or like a new tab if its project or worktree is gone. Each file opens again from its `FilePlace` (device, `FileRoot` and path; not the place in it). `RightSidebar::new` drops saved tabs of a kind that doesn't exist and files of a device that's no longer paired. `drop_gone_files` drops the ones whose project or worktree is gone, once their host has said which it has. A file on a device that's offline stays.

**File tree**, for the active tab's worktree or project:

1. `sync` runs on every `Workspace` change. When `Workspace::active_files` gives another host or root, it starts `Client::watch_files` and calls `reset`.
2. `load` lists a folder (`Client::list_directory`) into `open`, the map of open folders. `rebuild` flattens `open` into `rows`, which `uniform_list` draws with `row`.
3. The watch's `FilesChanged` goes to `changed`, which re-reads the open folders it touches with `refresh`. A `rescan` re-reads all of them.
4. New, rename and delete (`start_new`, `start_rename`, `open_delete_dialog`) call the client's `create_entry`, `rename_entry` and `trash_entry` through `run`, which re-reads the folder without waiting for the watcher, and shows hidden files if what was made or renamed is now one (`has_dot_name`).
5. `load_changes` asks for the files that differ from the last commit (`Client::list_changes`), after any file change and when the `GitWatch` says HEAD moved. `with_folders` adds the folders they're in, and `entry_color` gives the names their colors; an open folder has none, as its files show it.
6. `search` asks the host (`Client::search_files`), and `result` draws the matches instead of rows. Results don't follow file changes.

The file on screen in the right sidebar is marked (`entry`): `Workbench::viewed_file` says which it is, and the tree reads it in `render`, into `viewed`. It's compared with the tree's host and root, so a worktree's copy isn't marked in the project's tree.

"Reveal in file tree" in a file tab's menu is a `RevealInTree`: `Workbench` opens the tree if it's not on screen, and `reveal` opens the folders down to the file. `scroll_to_revealed` runs with each `rebuild` until they're loaded, and shows hidden files if it's one. The item is disabled for a file of another project or worktree than the tree's (`FilePlace::is_in_tree`).

Menus: `file_menu` for rows and results, `tree_menu` for the empty space. Add to Chat calls `Workspace::mention`: [the way from there](../architecture.md#adding-a-file-to-the-chat). Clicking a file opens it in the right sidebar: [the way there](../architecture.md#opening-a-file).

**Themes.** `announce_themes` says with a toast when a [theme](theme.md) came into the themes folder, which is how an agent's gets used. The shell also has `theme::follow_system` watch its window.

**Unreachable devices.** `ConnectionToast::sync` keeps one toast while the active tab is on another device that can't be reached. Closed by the user, it stays closed until that device has connected again. This device's own host shows a banner in the thread view instead.

**Account menu.** `menu` in `rail.rs` follows `AccountState` and dispatches [`account`](account.md)'s actions, which are handled globally, not here.

**Welcome.** Shown until `welcomed` in `device.json` is set, by finishing it, skipping it, or having projects already.

It goes through the `Phase`s: the mark draws itself and says hello (`HELLO` has the timing; any key or click skips it), then a step for the agents and one for the projects, then `Leaving`. `Shown` crossfades them; the first step waits until the mark is out of its way (`Mark::made_room`).

1. `AppShell::decide_welcome` waits for the local host's first snapshot. Until then the window is blank, so neither the shell nor the welcome flashes by.
2. `Welcome::new` checks the agents and asks for `Client::recent_folders`, where the agents were used before ([`host`](host.md#recent-folders)). `check_unready` checks the ones that aren't ready again whenever the window becomes active, as the user may be back from installing one.
3. Picking a folder, a recent one, one from `choose_folder` or one dropped on the step, only marks it. `start` makes the default agent one that's ready (`use_a_ready_agent`), adds the projects, and `open_added` waits until the store has the first.
4. `leave` → `WelcomeEvent::Done` → `on_welcome_done` opens a draft in it, still covered. The steps fade while the mark goes to the middle of the window.
5. `WelcomeEvent::Rested`, once it stands still → `Transition::open` takes over from the same frame and unfolds it into the app. With reduced motion the screen just goes.

The mark is the progress (`Welcome::target`): its left half is the agent, its right half the project. Enter, escape, the arrows and space work while the welcome itself has the focus (`key_down`), so not in a sign-in's field. The `ShowWelcome` command ("Welcome screen" in the palette) opens it again. To see it as a new user, start with an empty `KUNE_HOME`.

**Usage rings.** With `show_rail_usage` on, `usage_rings` draws one per enabled agent of this device that has limits, filled to `HarnessUsage::tightest`: the limit that's used up or runs out first. The drawing is [`usage`](usage.md)'s. Hovering shows all of them (`usage_card`), a click opens the Providers settings, where the Usage section is. The shell re-renders on `HostStoreEvent::HarnessUpdated` for them.

**Restarting into an update.** `crates/kune/src/restart.rs` drives it ([`kune`](kune.md)); the shell only draws. The old version's shell folds its panels into the mark (`fold`), which runs laps until the new one is ready and then stands still (`rest`). The new version's starts as the same still mark (`arrive`), and once it's alone (`unfold`) rolls the version's digits, waits for the workspace to be loaded and unfolds.

- `Transition::pose` gives a `Pose` for the time: `folding` and `unfolding` are pure functions. `Transition::draw` paints it on a canvas under the shell's contents, which only fade (`Fade`).
- `Workbench::columns` says where the panels are, so what folds is what's on screen. With a side closed, parts of the center stand in for it (`slices`).
- While it runs, `Workbench::staged` makes the workbench's own background and borders transparent, the canvas draws them, and the panels (`Workbench::embed`) aren't cached.
- With reduced motion, or under the welcome screen, the mark and the app only fade.

## Changing things

- **The restart's animation**: the last frame of `folding` and the first of `unfolding` have to stay the same, also between versions: the old process may be an older release. So the still mark's size, place, color and label shouldn't change.
- **A step of the welcome**: a `Phase`, its `Presence` in `Shown`, its content in `Welcome::render`, and its keys in `key_down`. The mark has only two halves, so decide what fills them in `target`.
- **A shell-wide action**: add it to `actions!` and to the `keymap::register` call in `lib.rs`, then a handler and its `.on_action` in `AppShell::render`. The palette and the Keyboard settings page pick it up. A new group name falls back to a generic icon in the palette (`command_entry` in `crates/command_palette/src/entries.rs`). For a button, dispatch the action and use `tooltip` from `lib.rs`, which shows the current shortcut.
- **A right sidebar panel**: a `PanelKind` variant, its arms and `PanelKind::ALL`, unless it can't open empty; `DEFAULT_TABS` if it starts open; its shortcut goes in `PanelKind::keys`. Its content goes in the match on the kind in `RightSidebar::render`. A panel with state needs an entity kept on its `PanelTab`, like `terminal`. Only its kind is saved; more needs a field on `WorkbenchState`, like `right_files`. Give it focus in `focus_active`. To follow the active tab, do as `FileTree` does.
- **A panel in the workbench**: a `Panel` variant, its arms in `workbench.rs`, its place in `Workbench::recent`, and a `self.panel` call in `Workbench::render`.
- **A category**: a `Category` variant, its arms and `ALL`, a `Show…` action handled in `AppShell::render`, and its arm in `Workbench::render`. `ShowThreads` isn't a keymap command while it's the only one.
- **Saved layout state**: a field on `WorkbenchState`, read in `Workbench::new`, written in `Workbench::save`.
- **A file menu item**: `file_menu`, and `tree_menu` if it makes sense for the root. Wrap the handler in `action`. Hide it behind `local` if it needs this device's disk.
- **An agent on the welcome screen**: it's there by itself if it runs a CLI; its install command and guide go in `install`.
- **A dialog over everything**: a child in `AppShell::render`, placed by the order below.

## Gotchas

- Something must always have focus, or actions dispatch above `AppShell` and do nothing. `AppShell::new` focuses the shell, and `toggle_panel` and `keep_focus` call `focus_workspace` when the panel with focus goes, closed or hidden by a narrower window. Do the same for anything focusable that can leave the window.
- Any one panel at its `min` has to fit beside `CENTER_MIN` in the smallest window (`window_min_size` in `crates/kune/src/main.rs`), or opening it there does nothing.
- `Workbench::layout` works from the window's width, less the rail, `GUTTER` and `BORDERS`. Something new beside the workbench has to come off it too.
- During a restart the shell has no key context, so no shortcut works, and an invisible layer takes the clicks below the title bar.
- `sync_pages` has to run in every frame, so it's in `AppShell::render`, which nothing caches. Anything new that covers the window without `ui`'s floating elements has to count in its `hidden`.
- Render order matters: the palette comes before the settings, so that it hands focus back before they take it. The pairing dialog comes after both, to be drawn over them.
- While the welcome covers the window, the top bar and workbench aren't rendered, so `open_welcome` moves the focus to the welcome, and `on_welcome_done` to the shell until the app has unfolded.
- The welcome has the shell's background (`surface`), and its mark rests at `still_mark`, or the hand over to `Transition` would show.
- The workbench's panels are cached views, which re-render only on their own notify. Nothing in them may read device settings in render, and what they show from elsewhere has to be observed. `ThreadView` isn't cached: it reads the clock.
- Never cache the workbench, or anything else with cached views in it. When GPUI draws a cached view again, it draws every cached view in it too, so each change in a chat would redraw all the panels. And if the outer one is uncached for a frame while the inner ones aren't, GPUI panics (`range start index … out of range` in `reuse_layouts`).
- `Category::id` and `PanelKind::id` are saved; don't rename them.
- `right_tabs` in `device.json` stays a list of strings: an older version that can't read it would lose the whole file. What a file tab needs is in `right_files`, one for each `"file"`, in order.
- Most of the shell's shortcuts with ctrl don't work inside a terminal, whose shell needs them (`SHELL_KEYS` in [`terminal`](terminal.md)). There `terminal::Close` closes the tab instead of `CloseTab`.
- `active_terminal` waits for `Workspace::is_restored`: before that no tab is active, and the shell would start in the home folder. With a `TerminalPlace` it waits for this device's projects instead, to know if its own is still there.
- A click in the center moves focus out of the right sidebar (in `Workbench::render`), or `CloseTab` would keep closing the sidebar's tabs.
- Top bar buttons need `.occlude()`, or Windows treats them as part of the drag area.
- Paths in the file tree are relative to its root, with `/` between names. Only `absolute` turns them into the host's style. Open in Default App, Reveal and Copy Path exist only for this device: another host's paths mean nothing here.
- On Linux only listed folders are watched ([`host`](host.md)), so a change in a folder that was never open colors it with the next change elsewhere, or a refresh.
- A new name or rename is committed on blur too, so `finish_new` and `finish_rename` take the edit out before they blur the field.
- Closing the file tree drops its entity, with its open folders and its watch.

## Tests

`cargo test -p app_shell`: new names in `file_tree.rs`, the tree following tabs and git and the right sidebar closing with its last tab in `workbench.rs`, `ConnectionToast` against a fake transport in `connection.rs`, when shells start, who gets the shortcuts, that a file has one tab, which come back after a restart and what's asked before one closes in `right_sidebar.rs`, and what makes an agent ready in `welcome.rs`. `fake_host.rs` is a local host for them that connects, has the state it's given and answers nothing.
