# AGENTS.md

Kune ("together" in Esperanto) is a desktop app for running coding agents (Claude Code, Codex and others) side by side. Rust + GPUI. Default branch: `main`. https://kune.codes

## Crates

Crates live in `crates/`, each with a short doc in `docs/crates/<name>.md`: read it before working on that crate.

App:

- `kune`: the binary; starts the in-process host and the main window
- `app_shell`: window layout, shell-wide actions, file tree, right sidebar
- `workspace`: tabs, their history, the tab bar
- `sidebar`: hosts, projects and threads
- `thread_view`: a thread's timeline and composer
- `settings_ui`: the settings dialog
- `command_palette`: search over chats, projects and commands
- `model_picker`, `project_picker`: pickers
- `notifications`: sounds, toasts and system notifications

Shared UI:

- `ui`: components; look here before building one
- `theme`, `assets`, `platform`: colors; embedded files; window chrome
- `markdown`, `diff`: streaming markdown; one file's changes
- `link_preview`, `project_icon`: linked pages' titles and icons; projects' icons
- `keymap`: rebindable commands

Hosts and agents:

- `protocol`: wire types and the shared state reducer; no I/O
- `host`: projects, threads, agent sessions; no GPUI
- `client`: the only layer between views and hosts
- `mcp`: Kune's MCP server for the agents
- `git`, `file_search`: used by the host

Account and devices:

- `account`: sign-in and tokens
- `identity`: this device's ID and keys
- `remote`: encrypted channels over the relay; no GPUI
- `devices`: pairing and trust, for the UI

Base: `settings`, `paths`, `logging`.

`server/` is a separate Bun + Hono app (accounts, devices, relay): [docs/server.md](docs/server.md).

## Dev loop

`bun scripts/dev.ts` rebuilds and relaunches on changes; theme JSON reloads live. If it's running, don't `cargo run` yourself. macOS bundle: `bun scripts/bundle.ts` (`--dev` for debug).

## Assets

- Icons are [Solar](https://icon-sets.iconify.design/solar/) SVGs. Add only ones you use: `bun scripts/icon.ts [--flip] <icon>[=<file-name>]`. Our own: `spinner`, `tab`, `kune`, `worktree`, `sidebar-*-filled`; brand marks: `claude`, `openai`.
- Sounds are made by `bun scripts/sounds.ts`; change them there, not the files.

## Docs

Agents read these files on every task, so every sentence costs tokens. Don't overexplain.

- Write only what the code can't say: why, invariants, gotchas, quirks of external tools, steps that span crates.
- Never document signatures, options, defaults, sizes, colors or timings, UI walkthroughs, test lists, dependencies, module tables, version history, or what's done "so far". If the reason for a value isn't obvious, document the reason.
- One fact per bullet, one or two sentences, said once. Link instead of repeating.
- A crate doc stays under 50 lines (`host`: 100). An entry above is one line.
- Most changes need no doc edit. When a documented fact changes, edit or delete its line; don't append. Over the limit, cut something.
- A new crate gets a doc and an entry above.

The same goes for code comments, commit messages and PR descriptions.

## Code style

- No comments by default, doc comments included. Add one only for a constraint, an external quirk or an invariant, in 1–4 lines.
- Library crates own a `thiserror` enum when callers match on errors; binaries use `anyhow` with `.context(...)`. No shared error crate.

## Git

- Never commit unless the user explicitly asks.
- Conventional Commits with a short subject; a body only when truly needed.
- Never add a `Co-Authored-By` trailer or any other attribution.
