# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project

Kune ("together" in Esperanto) is a desktop app for running multiple coding agents (Claude Code, Codex and others) side by side in one place. Tagline: "All your coding agents, together."

- Website: https://kune.codes
- npm: `@kunecodes/kune`
- Remote: `origin` → https://github.com/kunecodes/kune.git
- Default branch: `main`

## Stack

- Tauri 2 desktop shell (Rust, `src-tauri/`, identifier `codes.kune.app`)
- Frontend: React 19 + Vite + TypeScript (`src/`), dev server on port 1420
- Styling: Tailwind CSS v4 via `@tailwindcss/vite` (no config file; entry `src/index.css`)
- Package manager: bun

## Commands

- `bun install` — install deps
- `bun run tauri dev` — run the app with hot reload
- `bun run tauri build` — production build/installer
- `bun run build` — frontend only (`tsc && vite build`)
- `cargo check --manifest-path src-tauri/Cargo.toml` — check Rust side

## Git

- Commit messages follow Conventional Commits (`feat:`, `chore:`, `fix:`, …) with short subjects. Keep messages brief: a short subject line, body only when truly needed.
- Never add a `Co-Authored-By` trailer (or any other attribution footer) to commit messages.
- Never commit unless the user explicitly asks for it.