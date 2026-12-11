# command_palette

The command palette: a search box over every registered [`keymap`](keymap.md) command. Pick one to run it.

```
┌──────────────────────────────────────────────────────────┐
│ ⌕ Type a command                                         │
├──────────────────────────────────────────────────────────┤
│ ▌Settings       Opens or closes the settings        ⌘ ,  │
│  Left sidebar   Shows or hides the left sidebar     ⌘ B  │
│  Right sidebar  Shows or hides the right sidebar  ⌥ ⌘ B  │
└──────────────────────────────────────────────────────────┘
```

## API

- `command_palette::init(cx)`: binds the list's keys. Call once at startup, after `ui::init`.
- `CommandPalette::new(id)`: builder: `.open(bool)` (default `true`), `.on_dismiss(|window, cx| ...)`. Controlled like `ui::Modal`: render it with `open` from your state and set that to `false` in `on_dismiss`, which escape, an overlay click and running a command call. It can sit anywhere in the tree, but commands run from inside it, so put it inside the views that handle them.

```rust
.child(
    CommandPalette::new("command-palette")
        .open(self.command_palette_open)
        .on_dismiss(move |_, cx| view.update(cx, |this, cx| this.close_palette(cx)).ok()),
)
```

## Commands

- Lists `keymap::commands(cx)` in registration order, minus commands registered with `.in_palette(false)` and any whose action has no handler on the focus path (`window.is_action_available`). A crate's commands show up here as soon as it registers them.
- Each row shows the label, the description (muted, truncated) and the shortcut in effect as `Kbd` keycaps.
- Running one dispatches its action from the palette's focused input, so it bubbles up to the views around the palette, then calls `on_dismiss`. `AppShell` renders the palette before the `SettingsModal`, so the palette hands focus back before the settings take it.

## Search

- Case-insensitive. Every whitespace-separated word has to appear in the label, the description or the group.
- Labels that start with the query come first, then labels that contain it, then the rest; otherwise registration order.
- No matches: muted "No matching commands".

## Keys and mouse

- Up / down move the selection and wrap; page up / page down jump to the ends. The input passes up / down on, and `CommandPalette` context bindings pick them up.
- Enter runs the selected command. Escape closes the palette (`Modal`).
- Moving the pointer over a row selects it; clicking runs it.
- Each time it opens, the query is cleared, the first command is selected and the input is focused.

## Layout

A `bare` `ui::Modal`, `Large` (640px), `align_top(72px)`, height fits the content. A 48px row holds a borderless, unfilled `Large` `TextInput` with a search icon, with a border below. Under that, the list (6px padding, 2px gap) scrolls past 320px with a `Scrollbar`. Rows are 32px with 6px corners, and the selected one gets the `hover` background.

## Not yet

- Fuzzy matching and highlighting the matched text.
- Recently used commands first.
- Other sources (files, agents, chats).

## Dependencies

- `gpui`
- [`keymap`](keymap.md), [`theme`](theme.md), [`ui`](ui.md)
