# theme

The global color theme, the built-in themes and the user's own. Read the one in use with `cx.theme()` (the `ActiveTheme` trait); in UI code, text and icons take a `ui::Color` role instead.

## Map

- `src/lib.rs`: `Theme`, the `THEMES` table, `builtins`, `Theme::builtin`, and `Theme::is_faint`, which says what's hard to read.
- `src/colors.rs`: `ThemeColors` (the UI), `SyntaxColors` (code in [`markdown`](markdown.md) and [`diff`](diff.md)), `TerminalColors` (the 16 colors of a [`terminal`](terminal.md)); `ColorKey`, a color by its name in the file; `hex`, `parse_hex`, `contrast`.
- `src/file.rs`: `ThemeFile`, a custom theme as its file has it, `resolve`, which makes a `Theme` of it, and `ThemeError`.
- `src/registry.rs`: `Themes`, the global with the custom themes; `init`, `apply`, `select`, `preview`, `set_match_system`; `create`, `duplicate`, `import`, `export`, `edit`, `delete` and `restore`, its undo; the folder's `watch`.
- `src/guide.md`: the format, for people and agents. `guide` writes it to the themes folder as `README.md`.
- `src/tests.rs`: the tests.
- `assets/themes/*.json`: the built-in themes, embedded through `THEMES`; `LICENSES.md` credits the palettes that are others'.

## How it works

**Which one is on.** `settings.theme`, or with `match_system` either `light_theme` or `dark_theme`. `apply` finds it and sets the `Theme` global if it differs. It runs when `SyncedSettings` change, when the system turns light or dark (`follow_system`, called by [`app_shell`](app_shell.md) for its window), and after anything in the registry changes. `preview` goes before all of them: the settings show the theme being edited with it.

**IDs.** A built-in theme's is its file's stem, a custom one's `user:` and the stem. One that's missing falls back to Kune Dark or Light, and the settings keep it: settings are to be synced, theme files aren't yet.

**Custom themes** are files in `paths::themes_dir()`. A file only has what differs from its `base`, a built-in theme. `resolve` puts its colors over the base's, then `fill_in` mixes the interface colors it leaves out from its background and text, each as far between the two as in the base. So three colors make a whole theme.

**Changes on disk.** `watch` polls the folder. A file that breaks keeps its last colors and gets an `error`, which the settings show. A theme that came from outside is in `Themes::take_arrived` once, for the shell's toast.

**Editing.** `edit` changes the theme in memory at once and saves it a moment later, or on quit. `revision` and `unsaved` keep `watch` from putting an older file over it.

In debug builds `watch_builtin` reloads the built-in themes' files; `scripts/dev.ts` leaves that folder out of its rebuilds for this.

Pick a color by its role: `bg` is the window, `surface` panels and cards, `raised` what floats, `accent_fg` goes on `accent`.

## Changing things

- **A color**: a field in its struct in `colors.rs`, its key in every built-in theme and in `guide.md`, and its label in `label` (`crates/settings_ui/src/themes.rs`) if its name doesn't say it. If custom themes that don't have it should get it from their own background, add it to `fill_in`. If `Text` and `Icon` should take it, also a role in `Color` (`crates/ui/src/color.rs`).
- **A built-in theme**: a JSON file with every color, its ID in `THEMES` and in `guide.md`, and its palette's license in `LICENSES.md`. The settings list it by themselves.

## Gotchas

- Renaming a built-in theme's file loses the user's choice, and breaks the custom themes based on it.
- The server's sign-in pages read `dark.json` and `light.json`.
- Call `init` after `settings::init`. Tests of other crates only set the `Theme` global, so what they reach has to do without `Themes`.
- Colors are always opaque: `parse_hex` drops the alpha.
- Without a `base`, the background decides it. `edit` writes it down, or the base would change under the pointer.

## Tests

`cargo test -p theme`: every theme file is listed, complete and readable, the guide names every color, and files that come, change, break and go. Nothing catches a missing key at compile time.
