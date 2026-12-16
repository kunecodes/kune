# file_search

The [file tree](app_shell.md#file-tree) and [mention menu](thread_view.md#composer) share `file_search::search(root, query, cx)`. Await it inside a GPUI foreground task. Dropping that task cancels the search. An empty query lists files immediately. Other queries wait 140 ms before walking the local root on a background worker.

The mention menu includes hidden entries. The tree calls `search_with_hidden(root, query, show_hidden, cx)` to control whether the walk includes hidden files and folders. The walk skips `.git` and honors project ignore files. Each whitespace-separated term must appear in the relative path, ignoring case and slash direction. Exact filenames rank first, then filename prefixes, other filename matches and path matches. Ties favor shallower paths, then alphabetical order.

`Matches.paths` holds up to 500 relative paths. `Matches.hidden` gives the hidden flag for each path in the same order. The tree and search share `is_hidden(name, metadata)`, which checks dot prefixes and the Windows hidden attribute. `truncated` indicates more matches and `incomplete` indicates a walk error.

## Dependencies

- `gpui`, `ignore`
- Dev dependencies include `tempfile` for filesystem tests.
