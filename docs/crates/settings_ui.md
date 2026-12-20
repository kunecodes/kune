# settings_ui

The settings dialog. Separate from `settings`, which sits below `theme` and `ui` and can't render.

- Adding a setting: an `Item` in `Category::items` (`categories.rs`), usually with `setting_row` (has the reset dot) or `switch_row`. Give it search keywords. Neighbours with the same `section` share a card.
- A new category is a `Category` variant listed in `GROUPS`. `dev_only` groups show in debug builds.
- Keyboard lists every [`keymap`](keymap.md) command by itself.
- Providers follows `HarnessUpdated`; what goes wrong comes back as the status's `error`, so request errors are only logged. The binary path and the worktrees' location are device settings, handed to the host by [`kune`](kune.md).
- Archived covers every host's threads.
- A paired device the account no longer has keeps its row: Disconnect is its only way out.
- The dialog's state survives closing; only the search is cleared.
