# Kune themes

Each `.json` file in this folder is a theme. Kune picks up new files and changes by itself, within a second. Choose a theme in Settings → Appearance.

Kune writes this file: changes to it are lost.

## Format

```json
{
  "name": "Midnight",
  "base": "dark",
  "colors": {
    "bg": "#0b0d14",
    "text": "#e4e8f5",
    "accent": "#7aa2f7"
  },
  "syntax": { "keyword": "#bb9af7" },
  "terminal": { "blue": "#7aa2f7" }
}
```

- `name` is what Kune shows. The file's name is the theme's ID, so renaming the file makes it another theme.
- `base` is the built-in theme it starts from: `dark`, `black`, `catppuccin-mocha`, `tokyo-night`, `gruvbox-dark`, `rose-pine`, `light`, `sand`, `catppuccin-latte` or `rose-pine-dawn`. Pick a light one for a light theme. Without it, it's `dark` or `light`, whichever suits `bg`.
- Every color is optional and written as `#rrggbb`. There's no transparency.
- With a `bg` or `text`, the `surface`, `raised`, `hover`, `border` and `muted` you leave out are mixed from the two. `accentFg` becomes whichever of them reads better on the accent. Everything else comes from the base.

So `bg`, `text` and `accent` make a whole interface. `syntax` and `terminal` aren't mixed: set them too if the base's don't fit.

## `colors`: the interface

| Key | Where |
| --- | --- |
| `bg` | The window |
| `surface` | Panels and cards, close to `bg` |
| `raised` | What floats: menus, fields, popovers |
| `hover` | Rows and buttons under the pointer, and selected ones |
| `border` | Lines and outlines |
| `text` | Text |
| `muted` | Secondary text and icons |
| `accent` | Main buttons, switches and sliders |
| `accentFg` | Text on the accent |
| `success` | Finished, added |
| `danger` | Failed, removed, destructive |
| `warning` | Needs attention |
| `info` | Notes and links |

`surface`, `raised`, `hover` and `border` go in small even steps from `bg` towards `text`.

## `syntax`: code

`comment`, `keyword`, `string`, `number`, `constant`, `function`, `type`, `tag`, `attribute`, `property`, `inserted`, `deleted`

## `terminal`: the 16 terminal colors

`black`, `red`, `green`, `yellow`, `blue`, `magenta`, `cyan`, `white`, `brightBlack`, `brightRed`, `brightGreen`, `brightYellow`, `brightBlue`, `brightMagenta`, `brightCyan`, `brightWhite`

## Readable

Aim for a contrast of at least 4.5 to `bg` for `text` and `muted`, 4.5 between `accent` and `accentFg`, and 3 for the status and syntax colors. The theme's page in the settings marks the ones that are too faint.
