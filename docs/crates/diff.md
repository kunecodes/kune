# diff

One file's changes: worked out with `similar`, highlighted, and drawn as a single column. The timeline's edits and writes open onto it.

- Keep the `Diff` across renders: it holds the scroll position and the selection.
- Over 40 lines it starts out plain (highlighting costs about 0.3 ms a line in dev builds): run `take_highlighting()` on a background thread.
- `snippets` has no line numbers, since an edit's place in the file isn't known.
- A missing final newline is added on both sides first, so only that changing shows no change.
- Each side is highlighted whole, then cut into lines, so multi-line strings and comments keep their color.
- All lines are drawn, so big diffs need `max_lines`.
