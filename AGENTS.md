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

## Stack (apps/desktop)

- Tauri 2 desktop shell (Rust, `apps/desktop/src-tauri/`, identifier `codes.kune.desktop`)
- Frontend: React 19 + Vite + TypeScript (`apps/desktop/src/`), dev server on port 1420
- Styling: Tailwind CSS v4 via `@tailwindcss/vite` (no config file; entry `apps/desktop/src/index.css`)
- Package manager: bun

## Commands

Run from the repo root. `bun desktop <script> [args]` runs any `apps/desktop` script.

- `bun install` — install deps for all workspaces
- `bun dev` — run the desktop app with hot reload (dev config/icons)
- `bun run build` — build every workspace (`tsc && vite build` for desktop)
- `bun desktop tauri build` — production build/installer
- `bun desktop icons` — regenerate app icons
- `bun desktop dev:web` — Vite dev server only, no Tauri shell
- `cargo check --manifest-path apps/desktop/src-tauri/Cargo.toml` — check Rust side

## Git

- Commit messages follow Conventional Commits (`feat:`, `chore:`, `fix:`, …) with short subjects. Keep messages brief: a short subject line, body only when truly needed.
- Never add a `Co-Authored-By` trailer (or any other attribution footer) to commit messages.
- Never commit unless the user explicitly asks for it.