# AGENTS.md

Kune ("together" in Esperanto) is a desktop app for running coding agents (Claude Code, Codex and Grok, and Ollama's models in Claude Code) side by side. Rust + GPUI. Default branch: `dev`. https://kune.codes

## Crates

Crates live in `crates/`, each with a doc in `docs/crates/<name>.md`: where things are, how they work, what to watch for. Read it before working on that crate, and go from its map to the file instead of searching. For anything that spans crates, start at [docs/architecture.md](docs/architecture.md).

App:

- `kune`: the binary; starts the in-process host and the main window
- `app_shell`: window layout, shell-wide actions, file tree, right sidebar
- `workspace`: tabs, their history, the tab bar
- `sidebar`: hosts, projects and threads
- `thread_view`: a thread's timeline and composer
- `terminal`: a shell's screen and input
- `file_view`: a file's text, to read and edit, or its picture
- `html_page`: HTML pages agents made, live in the right sidebar
- `git_history`: repositories' commits, as a graph and one by one; the files changed since a commit or by a chat
- `settings_ui`: the settings dialog
- `command_palette`: search over chats, projects and commands
- `model_picker`, `project_picker`: pickers
- `notifications`: sounds, toasts, system notifications and the taskbar dot

Shared UI:

- `ui`: components; look here before building one
- `theme`, `assets`, `platform`: colors, built-in and custom themes; embedded files; window chrome
- `markdown`, `diff`: streaming markdown; one file's changes
- `mermaid`: mermaid source to a picture
- `link_preview`, `project_icon`: linked pages' titles and icons; projects' icons
- `voice`: the microphone and speech to text, on this device
- `usage`: how much of an agent's limits is used, drawn and in words
- `keymap`: rebindable commands
- `updater`: finds, checks and installs new versions; the handoff between them

Hosts and agents:

- `protocol`: wire types and the shared state reducer; no I/O
- `host`: projects, threads, agent sessions; no GPUI
- `client`: the only layer between views and hosts
- `mcp`: Kune's MCP server for the agents
- `git`, `file_search`: used by the host
- `computer_use`: lets agents use the apps on this computer with their own cursor; Windows and macOS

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

- Icons are [Solar](https://icon-sets.iconify.design/solar/) SVGs. Add only ones you use: `bun scripts/icon.ts [--flip] <icon>[=<file-name>]`. Our own: `spinner`, `tab`, `kune`, `worktree`, `changes`, `chevrons-down-up`, `pointer`, `sidebar-*-filled`; brand marks: `claude`, `openai`, `grok`, `ollama`, `github`.
- Sounds are made by `bun scripts/sounds.ts`; change them there, not the files.

## Docs

A doc's job is to save the next agent from searching: after reading it, they should know which file to open and what not to break.

- A crate doc has, as far as they apply: what it's for; **Map** (files and the main types and functions in them); **How it works** (the flows, by function name); **Changing things** (to add or change X, touch these places, other crates included); **Gotchas** (why, invariants, quirks of external tools); **Tests** (where they are, how to run them).
- Name files, types and functions exactly, so they can be searched for. No line numbers: they go stale.
- Leave out what one look at the code gives or what changes with every tweak: full signatures, sizes, colors, timings, UI walkthroughs, dependency lists, version history, what's done "so far". If the reason for a value isn't obvious, document the reason.
- Say things once, in the crate that owns them, and link. Scale with the crate: a small one needs a few lines, `host` a few hundred.
- When you move, rename or add something a doc names, or change a flow it describes, update the doc in the same change.
- Don't cut maps, flows or gotchas to make a doc shorter; delete them only when they're wrong.
- A new crate gets a doc and a one-line entry above.

Code comments, commit messages and PR descriptions stay brief.

## Code style

- No comments by default, doc comments included. Add one only for a constraint, an external quirk or an invariant, in 1–4 lines.
- Library crates own a `thiserror` enum when callers match on errors; binaries use `anyhow` with `.context(...)`. No shared error crate.

## Git

- Work goes to `dev`. `main` is what's live and only takes pull requests: merging one [releases the app and deploys the server](docs/crates/updater.md#making-a-release).
- Never commit unless the user explicitly asks.
- Conventional Commits with a short subject; a body only when truly needed.
- Never add a `Co-Authored-By` trailer or any other attribution.
