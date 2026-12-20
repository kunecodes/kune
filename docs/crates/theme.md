# theme

The global color theme, read with `cx.theme()`. Call `init` after `settings::init`.

- Themes are `assets/themes/*.json`, embedded through the `THEMES` table. `settings.theme` is the file stem, not the theme's `name`.
- Adding a color: a field in `ThemeColors` or `SyntaxColors`, and its camelCase key in every theme file. `cargo test -p theme` fails if one is missing.
- Debug builds reload the active theme's file live.
