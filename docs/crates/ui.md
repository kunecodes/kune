# ui

Shared GPUI components. Look here before building one; their options are the builder methods in the source.

| For | Use |
| --- | --- |
| Text, icons | `Text`, `Icon` / `IconName`, `harness_icon`, `Color`, `Avatar`, `Kbd`, `relative_time` |
| Controls | `Button`, `Switch`, `Slider`, `Checkbox`, `Select`, `TextInput`, `ShortcutInput` |
| Floating | `Tooltip`, `HoverCard`, `Popover`, `DropdownMenu`, `ContextMenu`, `Modal`, `Lightbox`, `Toast`, `Placement` |
| Layout | `Divider`, `LabeledDivider`, `Shelf`, `ResizablePanel`, `Scrollbar` |
| Progress | `Spinner`, `MarkSpinner`, `Shimmer`, `ProgressRing` |
| Motion | `Glide`, `FrameClock`, `Presence`, `slide`, `inert` |
| Selectable text | `TextSelection`, `keep_press` |

## Rules

- Call `ui::init(cx)` at startup for key bindings, and mount `toast_layer` once.
- Controls are controlled: they show the value given and report changes; the parent stores it. `Popover` and menus keep their own open state unless told.
- Modals and lightboxes animate out only if kept rendered with `.open(false)`.
- Everything must be static with reduce motion on.
- Motion that shouldn't skip on slow frames runs on a `FrameClock`. Repeating animations use GPUI's shared clock so they move in step.
- Inside `TitleBar`, `.occlude()` buttons ([`platform`](platform.md)). A menu trigger must not, or it keeps the click from the menu.

## Quirks

- Import `ui::Text` explicitly: `gpui::*` has a `Text` too.
- Elements drawn outside the app root (tooltips, drag previews) need `.sans()`: it sets the font and turns kerning on, which GPUI leaves off on Windows.
- `svg()` doesn't inherit the text color and paints nothing without one, hence `Icon`'s fallback.
- Windows' system UI font has no medium weight; it renders as semibold.
- Tooltip text doesn't wrap (GPUI lays it out at minimum width). An element takes a tooltip or a hover card, not both; a hover card can't hold controls.
- `Shimmer` paints glyphs one by one: highlights would split the run and lose kerning.
- `Scrollbar` goes after the scrolled element. It also eases the wheel, so elements without one scroll in jumps.
- `TextInput` passes `Paste` on when the clipboard holds files or no text, so a parent can attach them.
- `TextSelection` offsets count separators. Use `.row`, `.set_row_text` and `.remap_rows` over a virtual list.
- `MarkSpinner` redraws the logo's centre line from constants; change them with `assets/logo/logo.svg`.
- Icon file names must start with a letter. A renamed file breaks its uses at compile time.
