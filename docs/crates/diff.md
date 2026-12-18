# diff

One file's changes: worked out, highlighted, and drawn as a single column (removed lines over added ones). The timeline's edit and write calls open onto it (see [thread_view](thread_view.md#timeline)); meant for git later too.

## API

- `Diff` — the changes, computed when it's made, and highlighted too up to 40 lines. Keep it across renders: it also holds the sideways scroll position and its own `ui::TextSelection`. `path` is only used for the language, from its extension (or the name, for files like `Dockerfile`).
    - `Diff::between(path, old, new)` — two versions of a whole file: numbered lines, 3 lines of context, the rest left out.
    - `Diff::snippets(path, [(old, new), …])` — replaced snippets of a file, as an edit call has them. No line numbers, since their place in the file isn't known.
    - `Diff::created(path, text)` — a new file: every line added and numbered.
    - `.hunks()`, `.added()`, `.removed()`, `.text(max_lines)` (the code as a selection copies it).
    - `.take_highlighting() -> Option<Highlighting>` — for a longer diff, which starts out plain: `highlighting.run()` on a background thread gives the `Highlights` for `.set_highlights(..)`.
- `line_changes(old, new) -> (added, removed)` and `differs(old, new)` — a `Diff`'s counts, and whether it would show anything, without making one (no highlighting).
- `Hunk { skipped, lines }` — `skipped` is how many unchanged lines were left out since the hunk before, `None` between snippets.
- `Line { kind, number, text, tokens, changed }` — `kind` is a `LineKind` (`Context`, `Added`, `Removed`); `number` is the line in the old file if removed, else in the new one; `changed` are the words that differ when the line is an edited version of another (empty when it's new or all of it changed).
- `DiffView::new(&diff, id)` — builder, drawn with `.render(cx) -> AnyElement`. `id` must be unique among its siblings.
    - `.header(path)` — a bar with the file's icon, path and counts, for when nothing else names the file. A tool call's row already does.
    - `.max_lines(n)` — only the first `n` lines, over a "42 more lines" bar; `.on_show_all(|window, cx| ...)` makes it a button ("Show 42 more lines"). Controlled: the caller keeps whether it's open and then leaves `max_lines` out.
    - `.selection(&TextSelection)` — its text goes into an area around more than the diff (the thread's), instead of its own.

```rust
let diff = Diff::snippets("src/retry.rs", [(old, new)]);
DiffView::new(&diff, "edit-1").max_lines(24).render(cx)
```

## Diffing

- [`similar`](https://docs.rs/similar): patience diff by line with its indent heuristic, at most 200ms (the rest then counts as replaced). In a replaced block, each removed line is paired with the added one most like it (at least half the same), and the two are compared by identifier and symbol for `changed`.
- A missing newline at the end is added on both sides first, so adding a line after an unterminated one isn't a change to that one. A file that only gains or loses its last newline shows no change.
- Each side is highlighted as a whole with `markdown::highlight_code` and cut into lines, so strings and comments spanning lines keep their color. That takes about 0.3ms a line in dev builds, so longer diffs leave it to a background thread.

## Rendering

- A `surface` box with a `border` border and 9px corners, like the timeline's other tool output. Rows are 20px: line number (11px), `+` / `−`, code (`MONOSPACE`, 12px).
- Added and removed rows are tinted with the theme's `syntax.inserted` / `deleted` at 10%, changed words at 24%. A created file isn't tinted: only its signs are green.
- Long lines scroll sideways while the gutter stays; both are columns of rows of the same heights.
- Between hunks, a band with "9 unchanged lines" (empty between snippets).
- Only the code is selectable; numbers and signs don't copy.

## Tests

Unit tests: counts matching the diff's, hunks and the lines skipped between them, unterminated snippets, snippets without numbers, created files, changed words, tokens spanning lines, long diffs highlighted later (`model`), and cutting tokens and changed words into disjoint highlights (`view`).

## Not yet

- Side by side, wrapping, expanding the unchanged lines, only drawing the rows that show (for big git diffs).

## Dependencies

- `gpui`, `similar`
- [`assets`](assets.md), [`markdown`](markdown.md), [`theme`](theme.md), [`ui`](ui.md)
