# markdown

Agent messages as they stream: `pulldown-cmark` into a small block tree, re-parsing only the tail, repairing half-written syntax, and drawing it with GPUI. Drawn by [`thread_view`](thread_view.md) (`timeline.rs`) and, for whole files, [`file_view`](file_view.md) (`preview.rs`); those two and [`diff`](diff.md) use its highlighting.

## Map

- `src/stream.rs`: `Markdown`, one message's state. `set_source` does the incremental work; `web_links` lists links to load previews for, `diagrams` the mermaid sources to draw, `inline_codes` the code that may name files; it also keeps the `TextSelection` and each code block's scroll position.
- `src/document.rs`: `parse_document`, a whole file as `Section`s: a top-level block, its lines in the source, and a heading's anchor (`Anchors`, as GitHub names them). `Markdown::from_block` makes one drawable.
- `src/lines.rs`: `Scanner` (where finished blocks end), `starts_block`, and the fence helpers `repair.rs` shares.
- `src/repair.rs`: `repair`, with `scan` (open fence, last paragraph) and `close_inline` (emphasis, code, links).
- `src/parse.rs`: `parse` and the types (`Block`, `Inline`, `Span`, `Link`, `ImageLink`). `Builder` takes the events, `InlineBuilder` flattens nested styles into disjoint spans and finds bare URLs (`find_url`). `is_file` decides which images are blocks; `windows_path` gets back the backslashes CommonMark reads as escapes. `images` lists them for loading. `is_diagram` decides which code blocks are diagrams.
- `src/highlight.rs`: `Token`, `SELECTORS` (syntax scopes to tokens), `find_syntax` (language aliases), `CodeHighlighter` (incremental), `highlight_code` (one-shot), `LineHighlighter` (line by line from a `LineState`, for [`file_view`](file_view.md)), `warm_up`, `load_language` and `is_loaded`.
- `src/samples.rs`: `SAMPLES`, the code `load_language` highlights to load a language.
- `src/links.rs`: `titled` puts an icon by each link with a preview and a page's title in place of a bare address, moving spans and links along.
- `src/render.rs`: `Renderer` draws each block. `render_markdown_in` draws into a selection around more than this message, which is what the timeline uses; `render_markdown` has its own selection and no `Embeds` (images, diagrams, previews: what the caller draws or looks up; `open`: what a link that isn't the web's does; `files`: a `CodeFiles`, which makes inline code a link where its `find` gives a path). `row_content` gives what an undrawn message copies. `token_style` colors tokens. [`file_view`](file_view.md)'s previews are drawn by it too, so a change to how a block looks shows in both.

## How it works

- **Streaming:** `Markdown::set_source` returns early if nothing changed and starts over if the text isn't a continuation. Otherwise `Scanner::advance` reads the new whole lines; everything before the last block boundary is parsed once into `stable`, and the rest goes through `repair` and `parse` into `tail`.
- **Boundaries** are lines after a blank one, outside a fence, that can't continue a list (`starts_block`).
- **Highlighting:** each code block in the tail keeps a `CodeHighlighter` by its number in the message, which holds the parser state after its last whole line.
- **Loading languages:** `syntect` compiles a language's patterns when code first gets to them, up to half a second for TypeScript, so `Markdown` leaves code plain until its language is loaded. `unloaded` lists what's missing, the caller runs `load_language` in the background (`load_language` in `thread_view.rs`), and the next `set_source` highlights it. Diffs and previews are highlighted in the background as a whole. The file viewer reads its first rows on the UI thread, so there a new language can still take a moment.
- **Tokens** travel through `syntect`'s theme matching as fake colors (`encode`, `decode`), so the most specific selector wins.
- **Drawing:** `Renderer::inline` runs `titled`, then draws through `TextSelection::text_copying` ([`ui`](ui.md)), so a title copies as its address.
- **Files:** `parse_document` reads a file at once, so a link's address (`[a]: b.md`) can be anywhere in it; `Markdown` would lose one in another piece. Front matter becomes a YAML code block, and comments are left out (`Builder::for_document`).
- **Images:** the caller's `DrawImage` draws each by its number; until it does, the alt text shows.
- **Diagrams:** the caller's `DrawDiagram` draws a mermaid block in the code block's box; until it does, or if it can't, the code shows.

## Changing things

- A new block: `Block`, `Builder::start` and `end`, `Renderer::block`, and the walks over blocks: `images`, `diagrams`, `inlines` (behind `web_links` and `inline_codes`) in `parse.rs`, `highlight` in `stream.rs`. If its syntax flickers half-written, also `repair`.
- A new token: `Token`, `TOKENS`, `SELECTORS`, `token_style`, and `SyntaxColors` in [`theme`](theme.md).
- A language alias: `find_syntax`. A language agents often write: a sample in `SAMPLES`.
- Anything in the text that depends on previews must be the same in `row_content` as when drawn.

## Gotchas

- A loaded language takes memory for good, over 100 MB for TypeScript, so don't load them all at start.
- A construct that neither the sample nor the first code in a language has is compiled on the UI thread. If one is slow, add it to the sample.
- `set_source` is cheap to call every frame. Pass `streaming: false` once the message is final, or the tail stays repaired.
- `take_blocks` tells which blocks a section's lines are for, so `Builder` must push a top-level block by its end event.
- HTML other than comments and `<br>` shows as its source, in files too.
- Streaming a message and parsing it at once must give the same blocks.
- Web and `data:` images are never loaded: that would tell a server whatever an agent was talked into putting in the URL. They stay links. Images in headings and table cells are links too.
- A title can say anything, so hovering a link with a preview shows its URL.
- Previews change the text's offsets: give `row_content` the previews the message is drawn with, and don't swap them in while text is selected.
- Images are never part of the selection, so offsets don't move when one loads.
- `web_links`, `diagrams` and `inline_codes` leave out the tail while streaming, since a link, a diagram or code may be cut off.
- A drawn diagram's source is still added to the selection, so it copies as its code and offsets don't move when it arrives.
- Loading the syntaxes takes a moment, so `thread_view::init` calls `warm_up`. Dependencies are optimized in dev builds (root `Cargo.toml`); without that, highlighting stalls the UI thread.

## Tests

Unit tests in `parse.rs`, `stream.rs`, `repair.rs`, `highlight.rs` and `document.rs`. In `stream.rs`, `streaming_ends_up_the_same_as_parsing_at_once` and `markup_never_shows_while_streaming` feed `DOC` in a character at a time: add new syntax to `DOC`. `cargo test -p markdown`.
