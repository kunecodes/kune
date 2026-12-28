# diff

One file's changes: worked out with `similar`, highlighted, and drawn as a single column. The timeline's edits and writes open onto it, through `tools::diff` and `diff_body` in [`thread_view`](thread_view.md).

## Map

- `src/model.rs`: the changes, without UI.
  - `Diff`, made by `Diff::between` (two whole files), `Diff::snippets` (an edit call's replaced pieces), `Diff::created` (a new file) or `Diff::excerpt` (unchanged lines, for what a read gave an agent). It holds `Hunk`s of `Line`s.
  - `hunks` groups changed lines with their context; `edited` pairs each removed line with the added one most like it, and `compare` finds the words that changed between them.
  - `Highlighting`, `Highlights`: syntax colors to work out on another thread.
  - `changes`: only which lines differ, for the marks in [`file_view`](file_view.md).
  - `line_changes` and `differs`: the counts, and whether there's anything to show, without making a `Diff`. Rows use them on every render.
- `src/view.rs`: `DiffView`, the builder. `DiffView::body` draws the gutter and the code as two columns; `highlights` merges token colors and changed words into disjoint ranges, which `TextSelection` needs.

## How it works

- A short diff is highlighted as it's made. A longer one starts out plain: the caller runs `take_highlighting` on a background thread and hands the result to `set_highlights` (`ThreadView::make_diffs`).
- Each side is highlighted whole with `markdown::highlight_code`, then cut into lines, so strings and comments spanning lines keep their color.
- `DiffView::max_lines` and `on_show_all` are controlled: the caller remembers whether all of it shows (`ThreadView::show_whole_diff`).
- `DiffView::frameless` leaves out the border and background, for a diff inside a card.
- `DiffView::on_add_line` puts a `+` on the line under the pointer (`with_add`), for lines that are in the new file and have a number.

## Changing things

- How lines are matched or counted: `by_line`, which `hunks`, `changes` and `line_changes` all use, so a row's counts agree with its diff (tested).
- What a tool call's diff is made from: `edits` and `diff` in `crates/thread_view/src/tools.rs`.
- Colors: `syntax.inserted` and `syntax.deleted` in [`theme`](theme.md).

## Gotchas

- Keep the `Diff` across renders: it holds the scroll position and its own selection.
- `snippets` has no line numbers, since an edit's place in the file isn't known.
- A missing final newline is added on both sides first (`terminated`). Otherwise adding a line after an unterminated one would change that one too. So a change to only the final newline shows nothing.
- Diffing has a time limit, after which the rest counts as replaced, so a huge rewrite can't hang the UI.
- All lines given are drawn, not just the visible ones, so big diffs need `max_lines`.
- The gutter stays put while the code scrolls sideways, so both columns need rows of the same heights.

Unit tests are in `model.rs`: `cargo test -p diff`.
