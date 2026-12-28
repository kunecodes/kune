# keymap

Rebindable shortcuts. Crates register their commands; the Keyboard settings and the [command palette](command_palette.md) list them by themselves.

All in `src/lib.rs`: `Command` (a builder), `register`, the lookups `commands`, `command` and `keys_for`, the changes `set_keys` and `reset`, `conflicts`, and `apply`, which binds everything.

## How it works

The `Registry` global holds the commands. `settings.keybindings` holds only what the user changed, by action name (`app_shell::ToggleSettings`); `null` unbinds. On every change, `apply` clears GPUI's keymap, puts back the bindings of actions that aren't registered, then binds the commands last, so they win over others in the same context. Setting a command back to its default drops the override. Keys that don't parse are logged, left unbound and shown red in the settings.

## Changing things

**A command:**

1. The action, in `actions!` of the crate that handles it.
2. A `Command` in that crate's `keymap::register` call: `crates/app_shell/src/lib.rs` for what works anywhere, `crates/thread_view/src/lib.rs` for the thread. With a description (short, no trailing period), keywords for the palette's search, and a group.
3. An `.on_action` in the view with that key context: `AppShell::render`, or `ThreadView`'s.

`.in_palette(false)` keeps it out of the palette, `.in_settings(false)` out of the Keyboard settings. `.fold(label)` on neighbours that are alike makes them one row in the settings, which opens onto them. Its keys in a tooltip come from `keys_for`.

**A fixed key**, like arrows in a menu: plain `cx.bind_keys` in a component's own context, as in [`ui`](ui.md).

## Gotchas

- Don't `cx.bind_keys` a registered action: the next `apply` drops that binding.
- Use `secondary-` for cmd on macOS and ctrl elsewhere. Only `Command` resolves it, `KeyBinding::new` doesn't.
- Conflicts are flagged, never resolved, and only between commands with the same context string.
- GPUI prefers the deepest matching context. To beat a `TextInput`'s own key, the command's context must end in `> TextInput`; see `ACCEPT_SUGGESTION_CONTEXT` in `crates/thread_view/src/lib.rs`.
- Renaming an action or moving it to another crate loses the user's override.
- Call `init` after `settings::init` and before any `register`.

`cargo test -p keymap`.
