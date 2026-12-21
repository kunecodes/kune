# theme

The global color theme. Read it with `cx.theme()` (the `ActiveTheme` trait); in UI code, text and icons take a `ui::Color` role instead.

## Map

- `src/lib.rs`: `Theme`, `ThemeColors` (the UI), `SyntaxColors` (code in [`markdown`](markdown.md) and [`diff`](diff.md)), `TerminalColors` (the 16 colors of a [`terminal`](terminal.md)), the `THEMES` table, `init`, `resolve`, and in debug builds `watch`.
- `assets/themes/*.json`: the themes, embedded through `THEMES`.

## How it works

`init` resolves `settings.theme` and observes `SyncedSettings`, so picking another theme applies at once. An unknown name falls back to dark with a warning. In debug builds `watch` reloads the active theme's file; `scripts/dev.ts` leaves that folder out of its rebuilds for this. A file that breaks while you edit keeps the old colors and logs.

Pick a color by its role: `bg` is the window, `surface` panels and cards, `raised` what floats, `accent_fg` goes on `accent`.

## Changing things

- **A color**: a field in `ThemeColors`, `SyntaxColors` or `TerminalColors`, and its camelCase key in every theme file. If `Text` and `Icon` should take it, also a role in `Color` (`crates/ui/src/color.rs`).
- **A theme**: a JSON file and its `THEMES` entry. The picker in the settings lists it by itself.

## Gotchas

- `settings.theme` is the file's stem, not the theme's `name`, so renaming a file loses the user's choice.
- Call `init` after `settings::init`.

## Tests

`cargo test -p theme`: every theme file has every color. Nothing catches a missing key at compile time.
