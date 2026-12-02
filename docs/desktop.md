# apps/desktop

`@kunecodes/desktop` — the Tauri desktop app.

## Stack

- Tauri 2 desktop shell (Rust, `apps/desktop/src-tauri/`, identifier `codes.kune.desktop`)
- Frontend: React 19 + Vite + TypeScript (`apps/desktop/src/`), dev server on port 1420
- Styling: Tailwind CSS v4 via `@tailwindcss/vite` (no config file; entry `apps/desktop/src/index.css`)

## Commands

Run from the repo root.

- `bun dev` — run the desktop app with hot reload (dev config/icons)
- `bun desktop dev:web` — Vite dev server only, no Tauri shell
- `bun desktop tauri build` — production build/installer
- `bun desktop icons` — regenerate app icons
- `cargo check --manifest-path apps/desktop/src-tauri/Cargo.toml` — check Rust side
