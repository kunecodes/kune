# command_palette

A search over the registered [`keymap`](keymap.md) commands that runs the chosen one.

- Commands dispatch from inside the palette, so render it inside the views that handle them. Ones without a handler on the focus path, or with `.in_palette(false)`, aren't listed.
- Controlled like `ui::Modal`: set `open` to `false` in `on_dismiss`.
