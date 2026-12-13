# markdown

Markdown for agent messages, built to render while it streams: parsing with `pulldown-cmark` into a small block tree, incremental re-parsing as text is appended, a repair pass so half-written syntax doesn't flicker, and a GPUI renderer.

## API

- `Markdown` — the parsed state of one message. `Markdown::new(source, streaming)`, or `Markdown::default()` then `.set_source(source, streaming)`. `.blocks()` iterates the parsed `Block`s, `.source()` returns the text.
- `.set_source(source, streaming)` is cheap to call every frame: nothing happens if the source and flag are unchanged. A source that extends the previous one is parsed incrementally (see [Streaming](#streaming)); any other source starts over. `streaming: true` turns on the [tail repair](#tail-repair); pass `false` once the message is final.
- `render_markdown(&markdown, id, MarkdownStyle, cx) -> AnyElement` — the blocks as GPUI elements. `id` (a `SharedString` prefix) must be unique among its siblings; links, code block scrolling and copy buttons get `ElementId::NamedInteger(id, n)`. Text color is inherited from the parent, so a muted container renders muted markdown.
- `MarkdownStyle { text_size }` — base size (default `TextSize::Medium`, 13px); headings scale from it.
- `parse(&str) -> Vec<Block>` — one-shot parse, no repair.
- Types: `Block` (`Paragraph`, `Heading { level, content }`, `Code { lang, text }`, `List { start, items }`, `Quote`, `Table { alignments, head, rows }`, `Rule`), `ListItem { checked, blocks }`, `Inline { text, spans, links }`, `Span { range, style }`, `InlineStyle { bold, italic, strikethrough, code, link }`, `Link { range, url }`, `Alignment`.

```rust
let markdown = self.cache.entry(item.id).or_default();
markdown.set_source(&text, item.status == ItemStatus::InProgress);
render_markdown(markdown, format!("markdown-{}", item.id), MarkdownStyle::default(), cx)
```

## Parsing

- CommonMark plus GFM tables, strikethrough and task lists.
- Inline styles are flattened into sorted, disjoint `Span`s (only styled ranges), which is what `StyledText::with_highlights` needs. Nested emphasis becomes one span per style combination.
- Bare `http://` / `https://` URLs become links (trailing punctuation and unbalanced `)` stay outside).
- Tight list items' text gets a `Paragraph`, like loose ones. Images render as their alt text, linked. `<br>` is a line break; other HTML shows as text. Soft breaks are spaces.
- Code block `lang` is the info string's first word; one trailing newline is dropped.

## Streaming

`lines::Scanner` reads only whole new lines and finds block boundaries: a non-blank line after a blank line, outside a code fence, that isn't indented and doesn't start with a list marker (those can continue a list). Everything before the latest boundary parses the same on its own, so it's parsed once into `stable`; only the tail after it is re-parsed on each change. Streaming a message and parsing it at once give the same blocks (tested).

## Tail repair

While streaming, the tail is fixed up before parsing so it renders the way it will once finished:

- Open `**`, `*`, `_`, `~~` and `` ` `` in the last paragraph are closed (trailing spaces trimmed first so the closer counts); a half-typed closer (`**bold*`) is completed. Openers with nothing after them yet are dropped instead. `_` inside words and `*` between spaces aren't treated as emphasis.
- `[text` shows as `text`; `[text]` and `[text](partial-url` render as a link with an empty URL until the URL is done.
- Held back for a moment: a last line of only backticks or tildes (a fence being typed), a `-` / `=` line under text (would make a setext heading), a table until its delimiter row is complete, and a lone `|` starting a row.
- Inside an open fence nothing changes: the code block runs to the end.

## Rendering

- Paragraphs: `StyledText` with highlights (bold is semibold, italic, strikethrough; inline code in `MONOSPACE` on `raised`; links in `info`, underlined at 40%). Text with links is an `InteractiveText`; clicking opens `http(s)` and `mailto` URLs with `cx.open_url`, other URLs (relative paths) do nothing.
- Headings: semibold, 1.45× / 1.25× / 1.1× the base size for levels 1–3, base size below; 4px extra above levels 1–2.
- Code blocks: `surface` box with a `border` border and 8px corners; a 28px header with the language (muted, 11px) and a ghost copy button; the code unwrapped in `MONOSPACE` at 1px under the base size, scrolling horizontally (`restrict_scroll_to_axis`, so the wheel still scrolls the timeline).
- Lists: muted markers in a fixed column (`•`, `◦`, `▪` by depth; `N.` right-aligned for ordered lists; a 14px checkbox for tasks), 4px between items.
- Quotes: muted, 2px `border` line on the left. Rules: 1px `border` line.
- Tables: equal-width columns that wrap, `border` grid with 6px corners, semibold header on `surface`, cell alignment from the delimiter row.
- Blocks are 10px apart (6px inside list items); line height 1.55.

## Tests

Unit tests per module: span flattening, links and bare URLs, lists, code and tables (`parse`); boundaries (`lines`); each repair rule (`repair`); and in `stream`, that streaming a sample document char by char ends up equal to parsing it at once and never shows `*`, `` ` ``, `|`, `[` or a lone `-` as text along the way.

## Not yet

- Syntax highlighting in code blocks.
- Selecting text (GPUI text isn't selectable); copy is per code block for now.
- Footnotes, math, reference-style link definitions split across a block boundary.

## Dependencies

- `gpui`, `pulldown-cmark`
- [`theme`](theme.md), [`ui`](ui.md)
