# file_search

The [file tree](app_shell.md#file-tree) and [mention menu](thread_view.md#composer) share `file_search::search(root, query, cx)`. Await it inside a GPUI foreground task. Dropping that task cancels the search. An empty query lists files immediately. Other queries wait 140 ms before walking the local root on a background worker.

The walk includes dotfiles, skips `.git` and honors project ignore files. Each whitespace-separated term must appear in the relative path, ignoring case and slash direction. Exact filenames rank first, then filename prefixes, other filename matches and path matches. Ties favor shallower paths, then alphabetical order.

`Matches.paths` holds up to 500 relative paths. `truncated` indicates more matches and `incomplete` indicates a walk error.

## Dependencies

- `gpui`, `ignore`
- Dev dependencies include `tempfile` for filesystem tests.
