# theme

Global color theme for the UI.

## API

- `theme::init(cx)` — installs the built-in theme named by [`settings`](settings.md) `theme` as a GPUI global, and switches when that setting changes. An unknown name logs a warning and falls back to `dark`. Call once at startup, after `settings::init`. In debug builds it also polls the active theme's file in `assets/themes/` and reloads it live on save (parse errors are logged with `tracing::warn!` and the old theme stays).
- `cx.theme() -> &Theme` — via the `ActiveTheme` trait (implemented for `App`; `Context<T>` derefs to it).
- `Theme { name, colors: ThemeColors, syntax: SyntaxColors }`
- `Theme::builtin(name) -> Option<Theme>` — the embedded theme `assets/themes/<name>.json`.
- `Theme::dark()` — the embedded dark theme, the default.
- `theme::builtin_names()` — file stems of the built-in themes, the values `settings.theme` accepts.

```rust
use theme::ActiveTheme;

let colors = &cx.theme().colors;
div().bg(colors.bg).text_color(colors.text)
```

## Theme files

Themes live in `assets/themes/*.json` and are embedded with `include_str!` in the `THEMES` table in `crates/theme/src/lib.rs`. A theme is selected by file stem (`"dark"`, `"light"`), not by its `name`; the settings picker shows the `name`. To add a theme, add the file and a `THEMES` entry. Keys are camelCase; values are hex colors deserialized into `Hsla`.

| Key        | Use                                  |
| ---------- | ------------------------------------ |
| `bg`       | App background                       |
| `surface`  | Panels                               |
| `raised`   | Elevated elements (menus, popovers)  |
| `hover`    | Hover state                          |
| `border`   | Borders and dividers                 |
| `text`     | Primary text                         |
| `muted`    | Secondary text                       |
| `accent`   | Primary actions                      |
| `accentFg` | Text on `accent`                     |
| `success`, `danger`, `warning`, `info` | Status colors |

A second object, `syntax`, colors highlighted code (see [markdown](markdown.md#highlighting)): `comment` (drawn italic), `keyword`, `string`, `number`, `constant`, `function`, `type`, `tag`, `attribute`, `property`, and `inserted` / `deleted` for diffs. It deserializes into `SyntaxColors`.

## Adding a color

1. Add the field to `ThemeColors` (or `SyntaxColors`) in `crates/theme/src/lib.rs`.
2. Add the camelCase key to every file in `assets/themes/`.
3. Run `cargo test -p theme`; `builtin_themes_parse` fails if a key is missing.

## Dependencies

- `gpui`
- `serde`, `serde_json`, `tracing`
- [`settings`](settings.md)
