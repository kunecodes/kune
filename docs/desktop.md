# apps/desktop

`@kunecodes/desktop` — the Tauri desktop app.

## Stack

- Tauri 2 desktop shell (Rust, `apps/desktop/src-tauri/`, identifier `codes.kune.desktop`)
- Frontend: React 19 + Vite + TypeScript (`apps/desktop/src/`), dev server on port 1420
- Styling: Tailwind CSS v4 via `@tailwindcss/vite` (no config file; entry `apps/desktop/src/index.css`)

## Settings

Stored in `<home>/settings.json` (`~/.kune`, or `~/.kune.dev` in dev) as `{ "version": N, ...categories }`.

- Schema, defaults and `SETTINGS_VERSION`: `packages/shared/src/settings/schema.ts`. Give every value field a `.catch(default)` so bad or missing values fall back per field.
- Add a value setting: add the category/field to the schema, add a `setting({...})` entry to `SETTINGS` in `apps/desktop/src/features/settings/registry.ts` (label, description, search keywords, control), and give a new category a sidebar page in `features/settings/pages.tsx` with `valueSettingsPage(category, label, icon)`.
- Every setting row renders its title with `SettingLabel`, which shows a reset-to-default button next to the title once the value differs from the default.
- Custom pages (like Keybindings) are `{ id, label, icon, render(query), count(query) }` entries in `PAGES`; search shows every page whose `count(query) > 0`.
- Breaking change (rename/restructure): bump `SETTINGS_VERSION` and add `migrations[oldVersion]` in `features/settings/persist.ts`.
- Read in components with `useSettings((s) => s.settings.<category>.<key>)`; write with `useSettings.getState().mutate((draft) => { ... })`. Changes save automatically (debounced).
- Rust side (`src-tauri/src/json_file.rs`) only reads/writes JSON; an unparseable file is moved to `settings.invalid.json`.

## Projects

A project is a local folder; threads run in it and are grouped under it in the Threads sidebar.

- Stored in `<home>/projects.json` as `{ "version": N, "projects": [...] }`. Schema (`Project`, `PROJECTS_VERSION`): `packages/shared/src/projects/schema.ts`; malformed entries are dropped.
- `features/projects/store.ts` owns the list (`useProjects`, `addProject`, `loadProjects`). Selection and collapsed groups are UI state in localStorage (`kune.projects.ui`).
- Folders are picked with `tauri-plugin-dialog`; adding an already-added path just selects it. `projects_missing` flags folders that no longer exist (checked on load and window focus).
- Project icons: `projects_icons` (`src-tauri/src/project_icon.rs`) looks for a favicon/icon/logo in common spots (`public/`, `app/`, `src-tauri/icons/`, …), then one level into `apps/*` and `packages/*`, and returns data URLs. Looked up on startup and when a project is added; not persisted. `ProjectIcon` falls back to a folder icon.
- Rust side reuses `json_file.rs` (same read/write/invalid-file handling as settings).

## Threads and agents

The agent runtime is Rust crates under `src-tauri/crates/` (workspace root `src-tauri/Cargo.toml`):

- `proto` — wire types (`Thread`, `ThreadEvent`, `AgentEvent`). `bun desktop proto` regenerates their TypeScript in `packages/shared/src/proto/`; never edit those by hand.
- `harness` — the `Harness` trait and one module per agent CLI (`claude/`: `driver.rs` speaks the stream-json protocol, `normalize.rs` maps CLI frames to `AgentEvent`s). `process.rs` finds and spawns executables.
- `store` — SQLite at `<home>/kune.db`: threads plus their append-only, per-thread numbered event log. Migrations are the `MIGRATIONS` list; only ever append to it.
- `engine` — owns live sessions: numbers and stores events, broadcasts them, closes idle agents after 5 minutes and resumes them on the next prompt, and on startup ends turns left open.

Each thread stores a model choice and a permission mode (`PermissionMode`: `default`, `acceptEdits`, `plan`, `bypassPermissions`, named after the claude CLI's modes). A model change restarts the session on the next prompt; a mode change goes to a live session right away (`set_permission_mode`). Approving `ExitPlanMode` switches the thread to `default` and emits a `permissionMode` event, which the UI applies only past the listed thread's `lastSeq`. New threads start on the last model and mode picked on this device (`features/harnesses/models.ts`, `permissions.ts`).

Settings → Providers (`features/harnesses/components/ProvidersPage.tsx`) lists every registered harness. `harness_list` runs each harness's `info()`: where the CLI is found, its `--version`, and the newest release (Claude: the npm dist-tag for its `autoUpdatesChannel`, via `harness/src/release.rs`), so the page shows up to date / update available. The app checks on startup; opening the page re-checks if the last check is over 5 minutes old. `harness_update` runs its `update()` (`claude update` for Claude) and drops the cached model list, and `harness_models` with `refresh: true` lists models again. A harness without its own `info`/`update` shows as not installed and can't update.

Attachments: the composer takes files from the paperclip (`tauri-plugin-dialog`), paste and drop. Drafts hold them as paths; pasted and dropped files have none, so `attachments_save` copies them to `<home>/attachments/<uuid>/`. A `prompt` event carries `Attachment`s (`name`, `path`, `mime`). The Claude driver sends PNG/JPEG/GIF/WebP images up to ~3.75 MB as base64 image blocks and lists every other file (or larger image) by path under "Attached files:" for the agent to read. `attachments_preview` returns image data URLs for the chips.

`src-tauri/src/engine.rs` starts the engine and emits every event as `thread-event`; `commands/threads.rs` is the command surface. The UI only consumes events (`features/threads/store.ts` fills seq gaps from `threads_history`) and sends commands, so a remote device could consume the same stream.

Frontend: `features/threads/timeline.ts` folds events into display blocks; `ThreadBlock` renders them. Agent text and thoughts render through `components/Markdown.tsx` (react-markdown + GFM incl. footnotes, ids prefixed per message; links open in the system browser via `@/lib/links`, images show as links). Code blocks are highlighted by Shiki (`features/threads/highlight.ts`: JS regex engine, GitHub default dark/light picked by theme appearance, grammars lazy-loaded per language). `hooks/useStickToBottom.ts` keeps the transcript at the end while pinned: only scrolling up lets go, growth is followed only while a turn runs, each thread's scroll position is kept when switching, and "Jump to latest" shows while scrolled away. The Threads sidebar (projects with their threads) lives in `features/threads`; `features/projects` stays independent of threads.

## Navigation and tabs

- `features/navigation/store.ts` owns tabs and Back/Forward. A location is a thread or the new thread view for a project. Each tab has a location and its own `back`/`forward` stacks (session-only, capped at 50). Open tabs persist in localStorage (`kune.tabs`); there's always at least one.
- `useThreads.activeId` and `useProjects.selectedId` remain what's on screen. `listenTabs()` (mounted in `App`) shows the active tab on startup and writes changes to those stores back into the active tab's location. Switching tabs calls `showThread` / `showNewThread`.
- UI moves with `openThread(id, { newTab? })` / `newThread(projectId?)`, which add a history step in the active tab. `openThread` focuses the thread's tab if it's already open. `newThread` reuses a tab already on the new thread view, else opens one. `showThread` / `showNewThread` in `features/threads/store.ts` bypass history, so changing state directly (starting a thread, picking a project in the new thread view) replaces the current location instead.
- Tab bar: `features/navigation/components/TabBar.tsx`, in the titlebar after Back/Forward. Tabs shrink, then scroll; the drag spacer after them keeps a minimum width so the window stays draggable. Middle-click closes, drag reorders, the context menu closes tabs and has the thread's actions. In the sidebar, Ctrl/⌘-click or middle-click opens a thread in a new tab.
- Inputs: the titlebar arrows, `nav.back` / `nav.forward` (`Alt+Left`/`Alt+Right`, `⌘[`/`⌘]` on macOS), mouse side buttons, and the `tab.*` commands (`Mod+T`, `Mod+W`, `Ctrl+Tab` / `Ctrl+Shift+Tab`, `Mod+1`–`Mod+9`). History entries for threads that no longer exist are skipped; tabs for them close once threads load.
- Composer drafts live in `features/threads/drafts.ts` (localStorage `kune.drafts`): `thread:<id>` per thread, `new:<tabId>` per tab for the new thread view (cleared when the tab closes).

## Shelf

The tray tucked under the composer's top edge (`features/shelf/`). Place `<Shelf entries={...} />` right before a `Composer`; it hides itself when empty.

- An entry is `{ id, priority, urgent?, render(openness) }`. Entries sort by priority (`SHELF_PRIORITY`: `request` > `notice` > `progress`); only one is open at a time. `urgent` ones open by themselves; folding the open one keeps the rest folded until a new urgent one arrives.
- Render items with `ShelfItem` (built on `Collapsible`): folded it's one row (`icon`, muted `label`, `summary`, `meta`, and an `action` like "Review" or a caret); open, its `title` takes the row and its children show below. Use `shelfBodyClassName` / `shelfActionsClassName` / `shelfBoxClassName` to line content up with the title.
- Threads build their entries in `features/threads/components/shelf/ThreadShelf.tsx` (pending permissions and questions, the TodoWrite task list).
## Themes

- Themes live in `features/theme/themes/` (one file per theme, e.g. `kune-dark.ts`) as typed `Theme` objects (`id`, `name`, `appearance: "dark" | "light"` for native `color-scheme`, `colors`); `ThemeColors` in `features/theme/types.ts` is the token contract, so a theme missing a token won't compile. Register new ones in `THEMES` (`features/theme/registry.ts`); they show up in the Settings → Appearance → Theme select automatically.
- Each token is applied as `--theme-<token>` on `:root` and exposed to Tailwind as `--color-<token>` in `index.css` (`@theme static inline`). Adding a token means adding it to `ThemeColors`, every theme, and `index.css`.
- Use the token utilities (`bg-surface`, `shadow-shadow/80`, `bg-overlay`), never raw `black`/`white` or hex values, so components work in every theme.
- Setting: `appearance.theme` is a theme id (default `kune-dark`). Unknown ids fall back to the default.
- `useTheme()` returns the active `Theme` (for JS consumers like a terminal).
- The last theme id is cached in localStorage and applied in `main.tsx` before the first render so startup doesn't flash the wrong theme.

## Commands and keybindings

- Commands live in `features/commands/registry.ts`: `{ id, title, description, category, keybinding?, run }`. Add one there and it shows up in Settings → Keybindings and becomes bindable.
- Default shortcuts use `Mod` for the primary modifier (⌘ on macOS, Ctrl elsewhere), e.g. `"Mod+Shift+P"`, or `{ mac, other }` for per-platform defaults.
- `settings.json` only stores overrides: `"keybindings": { "<command id>": "Mod+K" | null }` (`null` unbinds). Resetting removes the entry.
- `features/keybindings/chord.ts` parses, formats and displays shortcuts and maps key events. Letters and digits follow the keyboard layout; other keys use the physical key.
- On macOS the native menu (`src-tauri/src/menu.rs`) is Tauri's default without Close Window, so `⌘W` reaches the app. Native menu shortcuts fire before the webview sees the key, so don't give menu items shortcuts the app uses.
- `useKeybindingDispatcher` (mounted in `App`) runs the command for a pressed shortcut. Show a command's shortcut with `useCommandChord(id)` + `<Shortcut chord={...} />`.

## Context menu

- `app/AppContextMenu.tsx` wraps the whole app and replaces the webview's native menu: Cut/Copy/Paste where they apply, Refresh, and Inspect in dev builds.
- A `ContextMenu` inside it takes over its own area (Base UI stops propagation), so feature menus just nest.
- Use `@/lib/clipboard` rather than `navigator.clipboard`: WebView2 blocks reading it.

## Toasts

- `toast(title, opts)` / `toast.success|error|warning|info|loading(...)` / `toast.promise(p, { loading, success, error })` / `toast.dismiss(id)` from `@/ui`. Callable from anywhere (global manager), not just components.
- Options: `description`, `timeout` (ms, `0` = sticky), `action: { label, onClick }`, `id` (reuse to update in place).
- Built on Base UI Toast (`ui/Toast.tsx`); `ToastProvider` is mounted in `App`. Stack sits bottom-right, expands on hover, swipe right/down to dismiss.

## Commands

Run from the repo root.

- `bun dev` — run the desktop app with hot reload (dev config/icons)
- `bun desktop dev:web` — Vite dev server only, no Tauri shell
- `bun desktop tauri build` — production build/installer
- `bun desktop icons` — regenerate app icons
- `cargo check --manifest-path apps/desktop/src-tauri/Cargo.toml` — check Rust side
- `bun desktop test:rust` — Rust tests (the live Claude test is `#[ignore]`d; run it with `cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml -p kune-harness -- --ignored`)
- `bun desktop proto` — regenerate the TypeScript protocol types
