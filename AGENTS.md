# AGENTS.md

This file provides guidance to coding agents when working with code in this repository. Keep it short: put area-specific detail in `docs/` and link it from the index below.

## Project

Kune ("together" in Esperanto) is a desktop app for running multiple coding agents (Claude Code, Codex and others) side by side in one place. Tagline: "All your coding agents, together."

- Website: https://kune.codes
- npm: `@kunecodes/kune`
- Remote: `origin` → https://github.com/kunecodes/kune.git
- Default branch: `main`

## Layout

Bun workspaces monorepo (`apps/*`, `packages/*`). One lockfile (`bun.lock`) at the root. Package manager: bun.

- `apps/desktop` (`@kunecodes/desktop`) — the Tauri desktop app
- `apps/server` (`@kunecodes/server`) — the Hono server on Bun
- `packages/shared` (`@kunecodes/shared`) — types, Zod schemas and constants shared by server and desktop

Apps depend on internal packages with `"workspace:*"`.

Inside each app, `@/*` maps to `src/*` (tsconfig `paths`; Vite reads it via `resolve.tsconfigPaths`, Bun natively). Use `@/` imports over relative `./`/`../` paths.

## Code style

- Don't write comments by default. Add one only when the code can't explain itself: a constraint, a quirk of an external API, or an invariant. Keep it to 1–4 lines.
## Docs

Read the relevant doc before working in an area:

- [docs/desktop.md](docs/desktop.md) — Tauri/React/Vite/Tailwind stack, desktop commands
- [docs/server.md](docs/server.md) — Hono server, env vars, server commands
- [docs/shared.md](docs/shared.md) — shared package rules, wire protocol

## Commands

Run from the repo root. `bun desktop <script> [args]` and `bun server <script> [args]` run any `apps/desktop` / `apps/server` script. Per-app commands are in the docs above.

- `bun install` — install deps for all workspaces
- `bun dev` — run the desktop app with hot reload
- `bun run build` — build every workspace

## Git

- Commit messages follow Conventional Commits (`feat:`, `chore:`, `fix:`, …) with short subjects. Keep messages brief: a short subject line, body only when truly needed.
- Never add a `Co-Authored-By` trailer (or any other attribution footer) to commit messages.
- Never commit unless the user explicitly asks for it.
