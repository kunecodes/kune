# AGENTS.md

This file provides guidance to coding agents when working with code in this repository.

## Project

Kune ("together" in Esperanto) is a desktop app for running multiple coding agents (Claude Code, Codex and others) side by side in one place. Tagline: "All your coding agents, together."

- Website: https://kune.codes
- Remote: `origin` → https://github.com/kunecodes/kune.git
- Default branch: `main`
- Stack: Rust + GPUI

## Crates

Workspace crates live in `crates/`. Each has a doc in `docs/crates/`; read it before working on that crate, and update it when you change the crate's API or behavior. New crates get a new doc and an entry here.

- `kune` — app binary; boots GPUI, starts the in-process host and connects the client to it (`local_host`), and opens the main window. [docs/crates/kune.md](docs/crates/kune.md)
- `app_shell` — window layout: top bar, rail (its `Category` buttons pick what the workbench shows; only Threads so far), and the `Workbench` (left sidebar, center, right sidebar with its tabs: `RightSidebar`, `PanelKind`, mock content so far); sets up the global `Workspace`, owns the `Sidebar`, and handles the shell-wide actions (new thread, tabs, back / forward). [docs/crates/app_shell.md](docs/crates/app_shell.md)
- `assets` — embeds `assets/icons` and `assets/fonts` (Geist, Geist Mono), serves them as GPUI's `AssetSource`, and registers the fonts (`load_fonts`). [docs/crates/assets.md](docs/crates/assets.md)
- `client` — the layer between the GPUI views and the host: handshake, request/reply matching, and the host and thread states (kept current with `protocol`'s reducer) as GPUI entities. Depends on `protocol`, not `host`. [docs/crates/client.md](docs/crates/client.md)
- `command_palette` — the command palette (`CommandPalette`): searches the registered `keymap` commands and runs the chosen one. [docs/crates/command_palette.md](docs/crates/command_palette.md)
- `file_search` — background filename and relative path search shared by the file tree and composer mention menu. [docs/crates/file_search.md](docs/crates/file_search.md)
- `host` — the host, no GPUI: `Host::start(HostConfig)` runs it on its own thread and tokio runtime; clients talk to it only in protocol messages over a `Connection` (`host.connect()`). Being rebuilt feature by feature: so far the handshake, the SQLite `Store` (JSON-blob rows, append-only migrations), projects (`CreateProject` / `RemoveProject` / `GetProjectIcon`), attachments (`UploadAttachment` / `GetAttachment`: files kept in the host's attachments folder), thread records (`CreateThread` / `RenameThread` / `ArchiveThread`), text generation (`GenerateText`: a one-off answer from a harness, like a thread's title), skills (`ListSkills`: a harness's skills for a project, Claude Code's from `~/.claude` and the project's `.claude`), providers (`RefreshHarnesses` / `SignIn` / `SignOut` / `UpdateHarness`: each harness's CLI, where it is, its version and the latest, who's signed in; sent as `HarnessUpdated`), the host stream (snapshot + live events, no `Seq`), and running threads: one owner task per thread for its whole life, holding its harness session and the only writer of its stored, numbered events (thread streams: snapshot or replay, then live events and deltas). Harnesses: `ClaudeCode` (one `claude -p` stream-json process per session; attached images go as image blocks, every attachment's path in the text; context per API call) and the `FakeHarness`. [docs/crates/host.md](docs/crates/host.md)
- `identity` — device identity: `DeviceId` (UUIDv7, re-exported from `protocol`), name, and static X25519 keypair in `identity_dir()`; `Identity::load_or_create()`. [docs/crates/identity.md](docs/crates/identity.md)
- `keymap` — rebindable shortcuts: crates `register` `Command`s (action, label, default keys); applies `settings.keybindings` overrides live. [docs/crates/keymap.md](docs/crates/keymap.md)
- `logging` — `tracing` setup: daily log file in `logs_dir()`, stderr in debug, `KUNE_LOG` filter, `log` bridge, panic hook. [docs/crates/logging.md](docs/crates/logging.md)
- `markdown` — streaming markdown: `Markdown` parses with `pulldown-cmark`, re-parsing only the tail after the last block boundary and repairing half-written syntax while streaming, and highlighting code blocks incrementally (`syntect`); `render_markdown` draws it with GPUI. [docs/crates/markdown.md](docs/crates/markdown.md)
- `model_picker` — `ModelPicker`: a harness's models in a popover card (search, starred models, effort and fast mode), with the composer's chip or a custom trigger, and a model-only mode. [docs/crates/model_picker.md](docs/crates/model_picker.md)
- `paths` — filesystem locations (`~/.kune`, `~/.kune.dev` in debug). [docs/crates/paths.md](docs/crates/paths.md)
- `protocol` — wire types shared by host, client and relay: IDs, domain model, events, commands, messages, the shared state reducer, the codec, and the relay frame format. No I/O. [docs/crates/protocol.md](docs/crates/protocol.md)
- `platform` — per-platform window chrome (`window_options`, `TitleBar`, window controls, Linux resize handles) and main window state persistence. [docs/crates/platform.md](docs/crates/platform.md)
- `settings` — `SyncedSettings` (`settings.json`) and `DeviceSettings` (`device.json`) as GPUI globals: `cx.settings()`, `cx.device_settings()`, atomic saves, live reload of `settings.json`. [docs/crates/settings.md](docs/crates/settings.md)
- `sidebar` — the left sidebar (`Sidebar`): nav buttons at the top (`NavItem`: label, icon, action, its shortcut), projects (with the icon found in their folder) as collapsible groups of threads, archived group, context menus (rename, archive, remove project), keyboard navigation, `add_project`. [docs/crates/sidebar.md](docs/crates/sidebar.md)
- `settings_ui` — the settings dialog (`SettingsModal`): search and grouped categories on the left, the category's settings on the right (appearance, keyboard, providers: a tab per agent CLI with its status, account with sign in / out, version with update, Claude Code's binary; chats: the text generation model). [docs/crates/settings_ui.md](docs/crates/settings_ui.md)
- `theme` — global color theme (UI and syntax colors) loaded from `assets/themes/*.json`, selected by `settings.theme`. [docs/crates/theme.md](docs/crates/theme.md)
- `thread_view` — one open thread as a tab (`ThreadView`), or a new thread's draft that its first message creates: the timeline as a tail-following `ListState` of blocks derived from the items (tool calls as quiet one-line rows, back-to-back calls folded, a finished turn's work behind "Worked for" and a copy footer under its answer; assistant messages and reasoning as streaming `markdown`), a status row under a running turn (Working / Thinking / Waiting for you, elapsed), the composer (send / stop, the `/` command menu: per-harness commands sent as text, Claude Code's `/compact`, `/init`, `/code-review`, `/simplify`, `/security-review` so far; the `# AGENTS.md

This file provides guidance to coding agents when working with code in this repository.

## Project

Kune ("together" in Esperanto) is a desktop app for running multiple coding agents (Claude Code, Codex and others) side by side in one place. Tagline: "All your coding agents, together."

- Website: https://kune.codes
- Remote: `origin` → https://github.com/kunecodes/kune.git
- Default branch: `main`
- Stack: Rust + GPUI

## Crates

Workspace crates live in `crates/`. Each has a doc in `docs/crates/`; read it before working on that crate, and update it when you change the crate's API or behavior. New crates get a new doc and an entry here.

- `kune` — app binary; boots GPUI, starts the in-process host and connects the client to it (`local_host`), and opens the main window. [docs/crates/kune.md](docs/crates/kune.md)
- `app_shell` — window layout: top bar, rail (its `Category` buttons pick what the workbench shows; only Threads so far), and the `Workbench` (left sidebar, center, right sidebar with its tabs: `RightSidebar`, `PanelKind`, mock content so far); sets up the global `Workspace`, owns the `Sidebar`, and handles the shell-wide actions (new thread, tabs, back / forward). [docs/crates/app_shell.md](docs/crates/app_shell.md)
- `assets` — embeds `assets/icons` and `assets/fonts` (Geist, Geist Mono), serves them as GPUI's `AssetSource`, and registers the fonts (`load_fonts`). [docs/crates/assets.md](docs/crates/assets.md)
- `client` — the layer between the GPUI views and the host: handshake, request/reply matching, and the host and thread states (kept current with `protocol`'s reducer) as GPUI entities. Depends on `protocol`, not `host`. [docs/crates/client.md](docs/crates/client.md)
- `command_palette` — the command palette (`CommandPalette`): searches the registered `keymap` commands and runs the chosen one. [docs/crates/command_palette.md](docs/crates/command_palette.md)
- `file_search` — background filename and relative path search shared by the file tree and composer mention menu. [docs/crates/file_search.md](docs/crates/file_search.md)
- `host` — the host, no GPUI: `Host::start(HostConfig)` runs it on its own thread and tokio runtime; clients talk to it only in protocol messages over a `Connection` (`host.connect()`). Being rebuilt feature by feature: so far the handshake, the SQLite `Store` (JSON-blob rows, append-only migrations), projects (`CreateProject` / `RemoveProject` / `GetProjectIcon`), attachments (`UploadAttachment` / `GetAttachment`: files kept in the host's attachments folder), thread records (`CreateThread` / `RenameThread` / `ArchiveThread`), text generation (`GenerateText`: a one-off answer from a harness, like a thread's title), skills (`ListSkills`: a harness's skills for a project, Claude Code's from `~/.claude` and the project's `.claude`), providers (`RefreshHarnesses` / `SignIn` / `SignOut` / `UpdateHarness`: each harness's CLI, where it is, its version and the latest, who's signed in; sent as `HarnessUpdated`), the host stream (snapshot + live events, no `Seq`), and running threads: one owner task per thread for its whole life, holding its harness session and the only writer of its stored, numbered events (thread streams: snapshot or replay, then live events and deltas). Harnesses: `ClaudeCode` (one `claude -p` stream-json process per session; attached images go as image blocks, every attachment's path in the text; context per API call) and the `FakeHarness`. [docs/crates/host.md](docs/crates/host.md)
- `identity` — device identity: `DeviceId` (UUIDv7, re-exported from `protocol`), name, and static X25519 keypair in `identity_dir()`; `Identity::load_or_create()`. [docs/crates/identity.md](docs/crates/identity.md)
- `keymap` — rebindable shortcuts: crates `register` `Command`s (action, label, default keys); applies `settings.keybindings` overrides live. [docs/crates/keymap.md](docs/crates/keymap.md)
- `logging` — `tracing` setup: daily log file in `logs_dir()`, stderr in debug, `KUNE_LOG` filter, `log` bridge, panic hook. [docs/crates/logging.md](docs/crates/logging.md)
- `markdown` — streaming markdown: `Markdown` parses with `pulldown-cmark`, re-parsing only the tail after the last block boundary and repairing half-written syntax while streaming, and highlighting code blocks incrementally (`syntect`); `render_markdown` draws it with GPUI. [docs/crates/markdown.md](docs/crates/markdown.md)
- `model_picker` — `ModelPicker`: a harness's models in a popover card (search, starred models, effort and fast mode), with the composer's chip or a custom trigger, and a model-only mode. [docs/crates/model_picker.md](docs/crates/model_picker.md)
- `paths` — filesystem locations (`~/.kune`, `~/.kune.dev` in debug). [docs/crates/paths.md](docs/crates/paths.md)
- `protocol` — wire types shared by host, client and relay: IDs, domain model, events, commands, messages, the shared state reducer, the codec, and the relay frame format. No I/O. [docs/crates/protocol.md](docs/crates/protocol.md)
- `platform` — per-platform window chrome (`window_options`, `TitleBar`, window controls, Linux resize handles) and main window state persistence. [docs/crates/platform.md](docs/crates/platform.md)
- `settings` — `SyncedSettings` (`settings.json`) and `DeviceSettings` (`device.json`) as GPUI globals: `cx.settings()`, `cx.device_settings()`, atomic saves, live reload of `settings.json`. [docs/crates/settings.md](docs/crates/settings.md)
- `sidebar` — the left sidebar (`Sidebar`): nav buttons at the top (`NavItem`: label, icon, action, its shortcut), projects (with the icon found in their folder) as collapsible groups of threads, archived group, context menus (rename, archive, remove project), keyboard navigation, `add_project`. [docs/crates/sidebar.md](docs/crates/sidebar.md)
- `settings_ui` — the settings dialog (`SettingsModal`): search and grouped categories on the left, the category's settings on the right (appearance, keyboard, providers: a tab per agent CLI with its status, account with sign in / out, version with update, Claude Code's binary; chats: the text generation model). [docs/crates/settings_ui.md](docs/crates/settings_ui.md)
- `theme` — global color theme (UI and syntax colors) loaded from `assets/themes/*.json`, selected by `settings.theme`. [docs/crates/theme.md](docs/crates/theme.md)
- `thread_view` — one open thread as a tab (`ThreadView`), or a new thread's draft that its first message creates: the timeline as a tail-following `ListState` of blocks derived from the items (tool calls as quiet one-line rows, back-to-back calls folded, a finished turn's work behind "Worked for" and a copy footer under its answer; assistant messages and reasoning as streaming `markdown`), a status row under a running turn (Working / Thinking / Waiting for you, elapsed), the composer (send / stop,  skills menu: the harness's skills as pills, sent as `ContentBlock::Skill`, attachments: picked, dropped or pasted files and images uploaded to the host, shown above the field and above the sent message, opened in a `Lightbox` on click, the access chip: what the agent may do without asking, per harness, cycled by click or shift-tab and applied to a live session; the model picker (`model_picker`): model, effort and fast mode per thread; the context meter: a ring showing how full the context window is, from the harness's `ContextUpdated`; auto-title: "New thread" until the text generation model's title is back (the first line if it fails); centered while there are no items), the approval card (allow / allow for session / deny) or, for an agent's questions, the question card (options, own words, skip), loading / disconnected states; `ThreadStatusIcon`. [docs/crates/thread_view.md](docs/crates/thread_view.md)
- `ui` — shared UI components: `Button`, `Text`, `TextInput`, `ShortcutInput`, `Scrollbar`, `Divider`, `LabeledDivider` (a rule with a label in the middle, for timeline moments), `Shelf`, `Spinner`, `DotSpinner`, `Shimmer`, `ProgressRing`, `Tooltip`, `Popover`, `Menu` (`DropdownMenu`, `ContextMenu`), `Modal`, `TextSelection` (mouse selection + copy over read-only text), `Switch`, `Checkbox`, `Select`, `Kbd`, `Lightbox` (image viewer), `ResizablePanel`, `Placement` (floating positioning), `Color`, and `Icon` with a generated `IconName` per file in `assets/icons`, plus `harness_icon` (a harness's brand mark). [docs/crates/ui.md](docs/crates/ui.md)
- `workspace` — `Workspace` (a GPUI global: `Workspace::init` / `Workspace::global`): browser-style tabs (each shows a thread or a draft, with its own back / forward history; always one while a project exists), closing, reordering, and restoring tabs at launch; `TabBar` for the top bar; `new_thread` (opens a draft). [docs/crates/workspace.md](docs/crates/workspace.md)

## Dev loop

`bun scripts/dev.ts` rebuilds and relaunches the app on every change under `crates/` or `assets/`; theme JSON reloads live without a restart. If it's running, don't `cargo run` yourself.

macOS app bundle: `bun scripts/bundle.ts` (`--dev` for the debug build).

## Server

`server/` is a separate Bun + Hono app. [docs/server.md](docs/server.md)

## Icons

Icons are [Solar](https://icon-sets.iconify.design/solar/) SVGs in `assets/icons/`. Add only the ones you use: `bun scripts/icon.ts [--flip] <icon>[=<file-name>] ...` (e.g. `home-2-linear`); `--flip` mirrors horizontally (`sidebar-left` is a flipped `sidebar-minimalistic-linear`). `spinner.svg` is our own (Solar has no loading arc), `claude.svg` is Anthropic's mark, and `sidebar-{left,right}-filled.svg` are `sidebar-minimalistic-linear` with the panel filled in (from its `bold-duotone`).

## Code style

- Don't write comments by default. Add one only when the code can't explain itself: a constraint, a quirk of an external API, or an invariant. Keep it to 1–4 lines.

## Errors

- Library crates use `thiserror` enums when callers need to match on the error, e.g. `SettingsError::Parse` or `IdentityError::Corrupt`. Each crate owns its error type.
- Binaries and other top-level code use `anyhow` and add `.context(...)` to errors.
- No shared error crate; it turns into a dumping ground.

## Git

- Commit messages follow Conventional Commits (`feat:`, `chore:`, `fix:`, …) with short subjects. Keep messages brief: a short subject line, body only when truly needed.
- Never add a `Co-Authored-By` trailer (or any other attribution footer) to commit messages.
- Never commit unless the user explicitly asks for it.
