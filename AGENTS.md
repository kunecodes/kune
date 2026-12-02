# AGENTS.md

This file provides guidance to coding agents when working with code in this repository.

## Project

Kune ("together" in Esperanto) is a desktop app for running multiple coding agents (Claude Code, Codex and others) side by side in one place. Tagline: "All your coding agents, together."

- Website: https://kune.codes
- npm: `@kunecodes/kune`
- Remote: `origin` → https://github.com/kunecodes/kune.git
- Default branch: `main`

## Layout

Bun workspaces monorepo (`apps/*`, `packages/*`). One lockfile (`bun.lock`) at the root.

- `apps/desktop` (`@kunecodes/desktop`) — the Tauri desktop app
- `apps/server` (`@kunecodes/server`) — the Hono server on Bun
- `packages/shared` (`@kunecodes/shared`) — types, Zod schemas and constants shared by server and desktop

Apps depend on internal packages with `"workspace:*"`. Package manager: bun.

Inside each app, `@/*` maps to `src/*` (tsconfig `paths`; Vite reads it via `resolve.tsconfigPaths`, Bun natively). Use `@/` imports over relative `./`/`../` paths.

## Stack (apps/desktop)

- Tauri 2 desktop shell (Rust, `apps/desktop/src-tauri/`, identifier `codes.kune.desktop`)
- Frontend: React 19 + Vite + TypeScript (`apps/desktop/src/`), dev server on port 1420
- Styling: Tailwind CSS v4 via `@tailwindcss/vite` (no config file; entry `apps/desktop/src/index.css`)

## Stack (apps/server)

- Hono on Bun (`Bun.serve`), entry `apps/server/src/index.ts`
- `src/app.ts` — the Hono app and routes; `src/env.ts` — env vars validated with Zod (exits on invalid)
- Env: `NODE_ENV`, `HOST` (default `127.0.0.1`), `PORT` (default `3000`). Bun auto-loads `apps/server/.env` (gitignored); keep `.env.example` in sync when adding vars

## packages/shared

- Holds ONLY types, Zod schemas and constants. The only dependency is `zod`.
- No Bun, Node or DOM imports — it must run in both server and desktop frontend. Its tsconfig loads no ambient types (`lib: ["ESNext"]`, `types: []`) to enforce this.
- No build step: `exports` points at `src/index.ts`. Re-export new modules from `src/index.ts`.
- Schema and inferred type share a name (`export const X = z.object(...)` + `export type X = z.infer<typeof X>`).
- Wire protocol lives in `src/protocol/messages.ts` (`ClientMessage` / `ServerMessage`, discriminated on `type`).

## Commands

Run from the repo root. `bun desktop <script> [args]` and `bun server <script> [args]` run any `apps/desktop` / `apps/server` script.

- `bun install` — install deps for all workspaces
- `bun dev` — run the desktop app with hot reload (dev config/icons)
- `bun run build` — build every workspace (`tsc && vite build` for desktop)
- `bun desktop tauri build` — production build/installer
- `bun desktop icons` — regenerate app icons
- `bun desktop dev:web` — Vite dev server only, no Tauri shell
- `cargo check --manifest-path apps/desktop/src-tauri/Cargo.toml` — check Rust side
- `bun server dev` — run the server in watch mode (`bun server start` without watch)
- `bun server typecheck` — type check the server
- `bun run --cwd packages/shared typecheck` — type check the shared package

## Git

- Commit messages follow Conventional Commits (`feat:`, `chore:`, `fix:`, …) with short subjects. Keep messages brief: a short subject line, body only when truly needed.
- Never add a `Co-Authored-By` trailer (or any other attribution footer) to commit messages.
- Never commit unless the user explicitly asks for it.