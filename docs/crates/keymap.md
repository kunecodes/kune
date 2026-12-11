# keymap

Rebindable shortcuts. Crates register their actions as `Command`s with a label and a default shortcut; the keymap binds them, applies the user's overrides from `settings.keybindings`, and rebinds live whenever those change. The settings dialog's Keyboard page lists every registered command.

## API

- `keymap::init(cx)`: re-applies the shortcuts whenever `settings.keybindings` changes. Call once at startup, after `settings::init`.
- `keymap::register(cx, commands)`: adds commands (replacing any with the same action name) and binds them. Call from your crate's `init`.
- `Command::new(label, action)`, builder:
  - `.description(text)`: shown under the label. Keep it short and simple, no trailing period ("Shows or hides the left sidebar").
  - `.group(name)`: heading in the Keyboard page (e.g. `"Workbench"`).
  - `.default_keys(keys)`: GPUI keystroke syntax, chords separated by spaces. `secondary-` is cmd on macOS and ctrl elsewhere.
  - `.context(predicate)`: key context it applies in (e.g. `"AppShell"`); none means everywhere.
  - `.in_palette(bool)`: whether the [command palette](command_palette.md) lists it (default `true`; off for the palette's own toggle). Getter: `.shows_in_palette()`.
  - Getters: `.name()` (the action name, e.g. `"app_shell::ToggleSettings"`), `.action()`, `.label()`, `.description_text()`, `.group_label()`, `.default_shortcut()`, `.key_context()`.
  - `.keys(cx)`: the shortcut in effect. `.is_modified(cx)`: differs from the default.
- `keymap::commands(cx)`, `keymap::command(name, cx)`: the registry, in registration order.
- `keymap::keys_for(&action, cx)`: the shortcut in effect for an action, for tooltips and menus.
- `keymap::set_keys(name, Option<&str>, cx)`: sets or unbinds (`None`) a shortcut. Setting it back to the default drops the override.
- `keymap::reset(name, cx)`: drops the override.
- `keymap::is_valid(keys, cx)`, `keymap::conflicts(name, cx)`: other commands with the same shortcut in the same context.

```rust
actions!(workspace, [NewChat]);

pub fn init(cx: &mut App) {
    keymap::register(cx, [
        Command::new("New chat", NewChat)
            .description("Starts a new chat")
            .group("Chat")
            .default_keys("secondary-n")
            .context("Workspace"),
    ]);
}

// Tooltip that follows the user's binding:
let tooltip = Tooltip::new("New chat");
let tooltip = match keymap::keys_for(&NewChat, cx) {
    Some(keys) => tooltip.keybinding(keys),
    None => tooltip,
};
```

That's all it takes for a command to show up in the Keyboard page, searchable, rebindable, with a reset dot, and in the command palette.

## Settings

`settings.keybindings` maps action name to keystrokes, and only holds overrides. `null` (or `""`) unbinds.

```json
"keybindings": {
  "app_shell::ToggleLeftSidebar": "cmd-shift-e",
  "app_shell::ToggleSettings": null
}
```

## Behavior

- **Ownership**: the keymap owns every binding of a registered action. Rebinding clears GPUI's keymap, puts back every binding of unregistered actions (e.g. `ui`'s text input keys), then binds the commands last so they win over other bindings in the same context. A `cx.bind_keys` binding for a registered action gets dropped on the next rebind.
- **Invalid shortcuts** (from a hand-edited file) get logged and left unbound; the Keyboard page shows them in red.
- **Comparisons** (default vs override, conflicts) parse both sides, so `secondary-b` equals `cmd-b` on macOS and modifier order doesn't matter.
- Conflicts are only flagged, never resolved: both bindings stay, and GPUI picks one. Only commands with the same context string count.

## Dependencies

- `gpui`, `tracing`
- [`settings`](settings.md)
- dev: `gpui` with `test-support`
