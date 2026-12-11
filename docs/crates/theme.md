# theme

Global color theme for the UI.

## API

- `theme::init(cx)` — installs the built-in dark theme as a GPUI global. Call once at startup. In debug builds it also polls `assets/themes/dark.json` and reloads the theme live on save (parse errors are logged with `tracing::warn!` and the old theme stays).
- `cx.theme() -> &Theme` — via the `ActiveTheme` trait (implemented for `App`; `Context<T>` derefs to it).
- `Theme { name, colors: ThemeColors }`
- `Theme::dark()` — parses the embedded dark theme.

```rust
use theme::ActiveTheme;

let colors = &cx.theme().colors;
div().bg(colors.bg).text_color(colors.text)
```

## Theme files

Themes live in `assets/themes/*.json` and are embedded with `include_str!`. Keys are camelCase; values are hex colors deserialized into `Hsla`.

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

## Adding a color

1. Add the field to `ThemeColors` in `crates/theme/src/lib.rs`.
2. Add the camelCase key to every file in `assets/themes/`.
3. Run `cargo test -p theme`; `dark_theme_parses` fails if a key is missing.
