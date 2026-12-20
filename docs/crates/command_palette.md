# command_palette

One search over chats, projects and the registered [`keymap`](keymap.md) commands. Any query can also be asked: it becomes a new thread's draft, never sent by itself.

- Commands dispatch from inside the palette, so render it inside the views that handle them. Ones without a handler on the focus path, or with `.in_palette(false)`, aren't listed.
- Threads keep the order they had when it opened, or working ones would move rows from under the selection.
- Give a command `.keywords(...)` for words people would look for that its label and description lack.
- "Recent files" is a placeholder until files can be opened.
- Controlled like `ui::Modal`: set `open` to `false` in `on_dismiss`.
