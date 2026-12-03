# apps/desktop

`@kunecodes/desktop` — the Tauri desktop app.

## Stack

- Tauri 2 desktop shell (Rust, `apps/desktop/src-tauri/`, identifier `codes.kune.desktop`)
- Frontend: React 19 + Vite + TypeScript (`apps/desktop/src/`), dev server on port 1420
- Styling: Tailwind CSS v4 via `@tailwindcss/vite` (no config file; entry `apps/desktop/src/index.css`)

## Settings

Stored in `<home>/settings.json` (`~/.kune`, or `~/.kune.dev` in dev) as `{ "version": N, ...categories }`.

- Schema, defaults and `SETTINGS_VERSION`: `packages/shared/src/settings/schema.ts`. Every field uses `.catch(default)`, so bad or missing values fall back per field.
- Add a setting: add the field to the schema, then an entry in `SETTINGS` in `apps/desktop/src/features/settings/registry.ts` (label, description, search keywords, control). New categories go in `CATEGORIES`.
- Breaking change (rename/restructure): bump `SETTINGS_VERSION` and add `migrations[oldVersion]` in `features/settings/persist.ts`.
- Read in components with `useSettings((s) => s.settings.<category>.<key>)`; changes save automatically (debounced).
- Rust side (`src-tauri/src/settings.rs`) only reads/writes JSON; an unparseable file is moved to `settings.invalid.json`.

## Commands

Run from the repo root.

- `bun dev` — run the desktop app with hot reload (dev config/icons)
- `bun desktop dev:web` — Vite dev server only, no Tauri shell
- `bun desktop tauri build` — production build/installer
- `bun desktop icons` — regenerate app icons
- `cargo check --manifest-path apps/desktop/src-tauri/Cargo.toml` — check Rust side
