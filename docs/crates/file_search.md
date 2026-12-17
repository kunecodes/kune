# file_search

Filename and relative path search, run by the [host](host.md) for `SearchFiles`, which feeds the [file tree](app_shell.md#file-tree) and the [mention menu](thread_view.md#composer). No GPUI and no threads of its own: the host calls it on its blocking pool, and the views wait 140 ms of no typing before asking.

`find(root, query, show_hidden, cancelled) -> Matches` walks `root`, skipping `.git` and honoring project ignore files; with `show_hidden: false` it also skips hidden files and folders. Each whitespace-separated term must appear in the relative path, ignoring case and slash direction. Exact filenames rank first, then filename prefixes, other filename matches and path matches. Ties favor shallower paths, then alphabetical order. `cancelled` is checked between entries and stops the walk.

`Matches.paths` holds up to `LIMIT` (500) relative paths. `Matches.hidden` gives the hidden flag for each path in the same order. `is_hidden(name, metadata)` checks dot prefixes and the Windows hidden attribute; the host's folder listing uses it too. `truncated` indicates more matches and `incomplete` indicates a walk error.

## Dependencies

- `ignore`
- Dev dependencies include `tempfile` for filesystem tests.
