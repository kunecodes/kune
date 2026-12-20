# markdown

Streaming markdown: `pulldown-cmark` into blocks, tail-only re-parsing, repair of half-written syntax, and a GPUI renderer.

- `set_source` is cheap to call every frame. Pass `streaming: false` once the message is final, or the tail stays repaired.
- `lines::Scanner` finds block boundaries; everything before the last is parsed once. Streaming a message and parsing it at once must give the same blocks (tested).
- Web and `data:` images are never loaded: that would tell a server whatever an agent put in the URL. They stay links. Images in files are blocks the caller draws.
- Links with a preview show the page's title, so hovering shows the URL: a title can say anything. Copying a whole title gives the address.
- Previews change the text's offsets: give `row_content` the previews the message is drawn with, and don't swap them in while text is selected.
- `web_links` leaves out unfinished blocks while streaming, since a link may be cut off.
- Highlighting is incremental too. `syntect` and the regex crates are `opt-level = 3` in dev; unoptimized they stall the UI thread.
