# keymap

Rebindable shortcuts. A crate `register`s its `Command`s (label, action, description, group, default keys, context) in its `init`; they show up in the Keyboard settings and the [command palette](command_palette.md) by themselves.

- Don't `cx.bind_keys` a registered action: the keymap owns its bindings and drops others on the next rebind.
- `settings.keybindings` holds only overrides; `null` unbinds.
- Use `secondary-` for cmd on macOS and ctrl elsewhere.
- Show shortcuts with `keymap::keys_for`, so they follow rebinds.
- Descriptions are short, without a trailing period.
- Conflicts are flagged, never resolved, and only within the same context string.
