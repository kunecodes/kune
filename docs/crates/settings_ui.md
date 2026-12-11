# settings_ui

The settings dialog. A separate crate because `settings` sits below `theme` and `ui`, so it can't render anything itself.

```
┌──────────────────┬───────────────────────────────────────────┐
│ [⌕ Search    ×]  │ Appearance                              × │
│                  ├───────────────────────────────────────────┤
│ Interface        │ Theme                       [ Dark    ⇅ ] │
│ ◐ Appearance     │ Colors for the whole app                  │
│ ⌨ Keyboard       │                                           │
│ Developer        │                                           │
│ ▢ Files          │                                           │
└──────────────────┴───────────────────────────────────────────┘
```

## API

- `SettingsModal::new(id)` — builder: `.open(bool)` (default `true`), `.on_dismiss(|window, cx| ...)`. Controlled like `ui::Modal`: render it with `open` from your state and set that to `false` in `on_dismiss`, which the ×, an overlay click and escape call. It can sit anywhere in the tree.

```rust
.child(
    SettingsModal::new("settings")
        .open(self.settings_open)
        .on_dismiss(move |_, cx| view.update(cx, |this, cx| this.close_settings(cx)).ok()),
)
```

## Layout

A `bare` `ui::Modal`, `XLarge` (880px) by 600px, split in two:

- Sidebar (220px, `surface`, border on the right, scrolls): a clearable search input, then the categories under group headings (muted, 16px between groups). Category rows are 32px: muted icon and `Large` label; hovered or selected rows get the `hover` background and the selected one's icon brightens.
- Content (`bg`): a 56px header with the title (16px semibold) and a ghost × on the right, a border below, then the settings as rows (label and muted description on the left, control on the right) split by dividers. Scrolls with a `Scrollbar`.
- A setting that differs from its `SyncedSettings::default()` value shows a 6px `text` dot 6px after its label. Hovering it swaps the dot for the `reset` icon ("Reset to default" tooltip); clicking writes the default back. Both moves run on a spring (the same feel as `ui`'s toggles): the dot grows in or shrinks away, and the icon fades in while scaling up from 60% and turning back from 45°. The slot stays mounted while unmodified so a reset can animate out. A newly shown dialog starts settled.
- The state (`SettingsView`: search input, selected category, scroll) lives in element state under the modal's id, so it survives closing. Each time it opens the search is cleared and focused; the category stays.

## Search

- Case-insensitive substring match against the category name, each setting's label and its keywords.
- While searching, the header says "Search results", no category is highlighted, and the content lists the matches from every category under its name. A category whose name matches shows all its settings.
- No matches: a muted search icon and "No settings match".
- Clicking a category clears the search and shows that category.

## Categories

| Group | Category | Setting | Control | Writes |
| --- | --- | --- | --- | --- |
| Interface | Appearance | Theme | `Select` of `theme::builtin_names()`, labeled by each theme's `name` | `settings.theme` |
| Interface | Keyboard | One per [`keymap`](keymap.md) command, under its group | `ui::ShortcutInput` | `settings.keybindings` via `keymap::set_keys` |
| Developer | Files | Settings file | Open: `settings::ensure_settings_file` then `open_with_system` | — |
| Developer | Files | Data folder | Open: `open_with_system(paths::home_dir())` | — |

Everything lives in `categories.rs`. To add a setting, add an `Item` to its category in `Category::items(cx)`: `Item::new(label, keywords, row)`, where `row` builds the whole row, usually with the `row(label, description, control)` helper, or `setting_row(label, description, modified, reset, control)` for a setting with a default (it adds the reset dot). Items can also be built at runtime (`label`, `keywords`, `section`, `row: Rc<dyn Fn>`); consecutive items with the same `section` get one subheading. A new category is a `Category` variant (label, icon, items) listed in a `Group` in `GROUPS`.

### Keyboard

Built from `keymap::commands(cx)`, so a crate's commands show up here as soon as it registers them; nothing to add in this crate. Each row is the command's label (plus the reset dot while it differs from its default) over its description, with its shortcut as keycaps (`ShortcutInput`) on the right. A warning replaces the description: "Also used by …" (`warning`) for a conflict, "Not a valid shortcut" (`danger`) for an unparseable one from the file. Search also matches the description, action name, group, default keys, and "shortcut" / "keybinding" / "hotkey".

Groups with `dev_only: true` (Developer) show in debug builds only, in the sidebar and in search.

## Dependencies

- `gpui`
- [`keymap`](keymap.md), [`paths`](paths.md), [`settings`](settings.md), [`theme`](theme.md), [`ui`](ui.md)
