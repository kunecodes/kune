# markdown

Markdown for agent messages, built to render while it streams: parsing with `pulldown-cmark` into a small block tree, incremental re-parsing as text is appended, a repair pass so half-written syntax doesn't flicker, and a GPUI renderer.

## API

- `Markdown` — the parsed state of one message. `Markdown::new(source, streaming)`, or `Markdown::default()` then `.set_source(source, streaming)`. `.blocks()` iterates the parsed `Block`s, `.source()` returns the text, `.selection()` the message's `ui::TextSelection` (kept across streaming updates, cleared when the source is replaced).
- `.set_source(source, streaming)` is cheap to call every frame: nothing happens if the source and flag are unchanged. A source that extends the previous one is parsed incrementally (see [Streaming](#streaming)); any other source starts over. `streaming: true` turns on the [tail repair](#tail-repair); pass `false` once the message is final.
- `render_markdown(&markdown, id, MarkdownStyle, cx) -> AnyElement` — the blocks as GPUI elements. `id` (a `SharedString` prefix) must be unique among its siblings; links, code block scrolling and copy buttons get `ElementId::NamedInteger(id, n)`. Text color is inherited from the parent, so a muted container renders muted markdown.
- `render_markdown_in(&markdown, id, MarkdownStyle, &selection, draw_image, find_preview, cx)` — the same, but its text goes into `selection`, an area around more than this message (the thread's); `.selection()` isn't used. `draw_image` (`DrawImage`: `&dyn Fn(number, &ImageLink) -> Option<AnyElement>`, `number` counting the message's images) draws its pictures; `None` leaves the alt text (see [Rendering](#rendering)). `find_preview` (`FindPreview`: `&dyn Fn(url) -> Option<LinkPreview>`) gives its links' titles and icons (see [Links](#links)); `None` leaves a link as written. `render_markdown` has neither.
- `images(blocks) -> Vec<ImageLink>` — the pictures in them, in order, for loading.
- `.web_links() -> Vec<SharedString>` — the `http(s)` links in it, in order, for loading their previews. While it streams, only those in finished blocks: a link still being written may be cut off. Not pictures'.
- `row_content(&markdown, find_preview, cx) -> RowContent` — what a message the list hasn't drawn copies, with the offsets the selection gives it (it renders into a scratch `TextSelection`). Give it the previews it's drawn with: they change the offsets.
- `MarkdownStyle { text_size }` — base size (default `TextSize::Medium`, 13px); headings scale from it.
- `parse(&str) -> Vec<Block>` — one-shot parse, no repair and no highlighting.
- `highlight_code(lang, text) -> Vec<(Range<usize>, Token)>` — one-shot highlighting outside markdown (the [`diff`](diff.md) view); `lang` is a language's name or file extension. `token_style(token, &SyntaxColors) -> HighlightStyle` is how a token is drawn.
- `warm_up()` — loads the syntax set on a background thread so the first code block doesn't wait for it. `thread_view::init` calls it.
- Types: `Block` (`Paragraph`, `Image(ImageLink { alt, url })`, `Heading { level, content }`, `Code { lang, text, highlights }`, `List { start, items }`, `Quote`, `Table { alignments, head, rows }`, `Rule`), `ListItem { checked, blocks }`, `Inline { text, spans, links }`, `Span { range, style }`, `InlineStyle { bold, italic, strikethrough, code, link }`, `Link { range, url, image }` (`image`: a picture's alt text), `Alignment`, `Token` (a highlighted code token's kind).

```rust
let markdown = self.cache.entry(item.id).or_default();
markdown.set_source(&text, item.status == ItemStatus::InProgress);
render_markdown(markdown, format!("markdown-{}", item.id), MarkdownStyle::default(), cx)
```

## Parsing

- CommonMark plus GFM tables, strikethrough and task lists.
- Inline styles are flattened into sorted, disjoint `Span`s (only styled ranges), which is what `StyledText::with_highlights` needs. Nested emphasis becomes one span per style combination.
- Bare `http://` / `https://` URLs become links (trailing punctuation and unbalanced `)` stay outside).
- Tight list items' text gets a `Paragraph`, like loose ones. An image in a file (`url` is a path or a `file://` URL) is a `Block::Image` of its own, splitting its paragraph; in a heading or a table cell it's its alt text, linked. So is one on the web (or a `data:` URL) anywhere: loading it would tell its server whatever an agent was talked into putting in the URL. A Windows path keeps its backslashes, which CommonMark takes as escapes (`C:\app\.out\a.png`). `<br>` is a line break; other HTML shows as text. Soft breaks are spaces.
- Code block `lang` is the info string's first word; one trailing newline is dropped.

## Streaming

`lines::Scanner` reads only whole new lines and finds block boundaries: a non-blank line after a blank line, outside a code fence, that isn't indented and doesn't start with a list marker (those can continue a list). Everything before the latest boundary parses the same on its own, so it's parsed once into `stable`; only the tail after it is re-parsed on each change. Streaming a message and parsing it at once give the same blocks (tested).

## Tail repair

While streaming, the tail is fixed up before parsing so it renders the way it will once finished:

- Open `**`, `*`, `_`, `~~` and `` ` `` in the last paragraph are closed (trailing spaces trimmed first so the closer counts); a half-typed closer (`**bold*`) is completed. Openers with nothing after them yet are dropped instead. `_` inside words and `*` between spaces aren't treated as emphasis.
- `[text` shows as `text`; `[text]` and `[text](partial-url` render as a link with an empty URL until the URL is done.
- Held back for a moment: a last line of only backticks or tildes (a fence being typed), a `-` / `=` line under text (would make a setext heading), a table until its delimiter row is complete, and a lone `|` starting a row.
- Inside an open fence nothing changes: the code block runs to the end.

## Highlighting

- Code blocks with a known language are highlighted with `syntect` and bat's syntax set from `two-face` (Rust, TypeScript/TSX, Python, Go, TOML, YAML, Dockerfile, diff, …). Aliases: `sh`/`shell`/`zsh`/`console` → bash, `jsonc` → json, `yml`, `ps1`/`pwsh`, `golang`, `c++`, `c#`/`csharp`, `objc`. No language, `text`, or an unknown one stays plain.
- Scopes map to a few `Token` kinds through scope selectors in `highlight.rs` (`SELECTORS`): comment, keyword, string, number, constant, function, type, tag, attribute, property, inserted, deleted. Operators and punctuation stay the text color. The selectors run through syntect's theme matching, so the most specific one wins; tokens travel as fake colors and are decoded after.
- Incremental like the parsing: each code block still in the tail keeps a `CodeHighlighter` (by its number in the message) holding the parser state after its last whole line, so an update only highlights the new lines, plus the unfinished last one from a copy of the state. A block that's moved into the stable part is highlighted once more and its highlighter dropped. A changed language or a rewritten block starts over.
- The regex crates and `syntect` are built with `opt-level = 3` in the dev profile too (root `Cargo.toml`); unoptimized they're too slow for the UI thread. In dev, a 600-line block takes ~60ms once, and streaming one costs ~0.3ms per update.

## Rendering

- Paragraphs: `StyledText` with highlights (bold is semibold, italic, strikethrough; inline code in `MONOSPACE` on `raised`; links in `info`, underlined at 40%). Text with links is an `InteractiveText`; clicking opens `http(s)` and `mailto` URLs with `cx.open_url`, other URLs (relative paths) do nothing, and a click that ends with text selected doesn't open anything.
- <a id="links"></a>Links with a preview (`links.rs`): an icon the text's size before the link (the page's, or a muted globe without one), and no underline under it. A bare address shows the page's title, or without one the address without its scheme, `www.` and last `/`, cut at 60 characters; a link with words of its own keeps them. The icon goes over five no-break spaces, which are part of the click target and keep it on the title's first line. An icon close to the background in lightness (`LinkIcon::lightness`, GitHub's black mark on the dark theme) gets a rounded tile in `text` under it. Hovering shows the URL, since a title can say anything. Copying a whole title gives the address as written; part of one copies as shown.
- Selection: the whole message is one `TextSelection` area (see [ui](ui.md#textselection)); every paragraph, heading, table cell and code block is a selectable text, so a drag selects across blocks. Copy joins top-level (and quoted) blocks with a blank line (`block_break`), other texts with `\n` and table cells with `\t`; list markers and code block headers aren't selected (the copy button keeps its press). With `render_markdown`, selection is per message; with `render_markdown_in`, it's the given area's.
- Images: what `draw_image` gives, else a muted line with an image icon and the alt text (the URL without one), its URL as a tooltip: while it loads, and if it can't be shown. Never part of the selection, so offsets don't move when one loads.
- Headings: semibold, 1.45× / 1.25× / 1.1× the base size for levels 1–3, base size below; 4px extra above levels 1–2.
- Code blocks: `surface` box with a `border` border and 8px corners; a 28px header with the language (muted, 11px) and a ghost copy button; the code unwrapped in `MONOSPACE` at 1px under the base size, colored by the theme's `syntax` colors (comments italic), scrolling horizontally (`restrict_scroll_to_axis`, so the wheel still scrolls the timeline; shift+wheel or a trackpad scrolls the code) with a small auto-hiding `Scrollbar` along the bottom. Each code block's `ScrollHandle` lives in the `Markdown` by its number in the message, so the offset survives streaming updates.
- Lists: muted markers in a fixed column (`•`, `◦`, `▪` by depth; `N.` right-aligned for ordered lists; a 14px checkbox for tasks), 4px between items.
- Quotes: muted, 2px `border` line on the left. Rules: 1px `border` line.
- Tables: equal-width columns that wrap, `border` grid with 6px corners, semibold header on `surface`, cell alignment from the delimiter row.
- Blocks are 10px apart (6px inside list items); line height 1.55.

## Tests

Unit tests per module: tokens for Rust, language aliases, and that highlighting a growing block matches highlighting it at once (`highlight`); span flattening, links and bare URLs, images (split out of paragraphs, kinds of paths, web ones left as links), lists, code and tables (`parse`); titles in place of addresses with the styles, links and copies moved along, short addresses (`links`); boundaries (`lines`); each repair rule (`repair`); and in `stream`, that streaming a sample document char by char ends up equal to parsing it at once (highlights included) and never shows `*`, `` ` ``, `|`, `[` or a lone `-` as text along the way.

## Not yet

- Copying a selection as markdown source.
- Footnotes, math, reference-style link definitions split across a block boundary.

## Dependencies

- `gpui`, `pulldown-cmark`, `syntect` (`regex-fancy`, no Oniguruma), `two-face` (bat's syntax set)
- [`link_preview`](link_preview.md) (its types), [`theme`](theme.md), [`ui`](ui.md)
