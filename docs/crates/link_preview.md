# link_preview

The title and icon of pages agents link to, fetched on its own threads and cached on disk. [`thread_view`](thread_view.md) loads them (`ThreadView::load_link_previews`) and [`markdown`](markdown.md) draws them (`links.rs`).

## Map

- `src/lib.rs`: `init` (the global and the worker threads), `load` (a shared task per URL), `loaded` (the result if it's there already), `LinkPreview`. `find` is what a worker does: cache, fetch, or the old copy. `preload` is for other crates' tests (`test-support`).
- `src/fetch.rs`: `target` decides what may be requested at all, `PublicResolver` where a connection may go. `Fetcher::page` gets a page's title and icon, `Fetcher::icon` an icon, remembered by its URL.
- `src/html.rs`: `parse`, a small scanner for a page's title and icon links, best first.
- `src/icon.rs`: `decode` (shrunk, squared, with limits) and `LinkIcon`, whose `lightness` tells `markdown` when a mark would vanish on the background.
- `src/cache.rs`: `Cache`, a file per link in `paths::link_previews_dir`, named by the URL's hash so the URL isn't in it.

## How it works

`load` returns the URL's shared task, or queues a job for a worker. `find` takes a fresh cache entry, else fetches and saves it; if the site can't be reached, it uses the old entry. With neither, the URL is forgotten, so the next `load` tries again.

## Gotchas

Fetching a link nobody clicked tells its site so, and an agent can be talked into putting what it knows in a URL. So:

- A link with a query is never requested; only its site's `/favicon.ico` is. Fragments are never sent.
- IP addresses, local names, credentials and links longer than `MAX_URL` are never fetched. A path or host name can still hold a little; `settings.link_previews` turns it all off (checked by `thread_view`, not here).
- Every connection, redirects too, goes through `PublicResolver`, which drops non-public addresses. That's why proxy settings are ignored: a proxy would resolve names itself.
- SVG icons are skipped: they can refer to other files.
- Only a successful HTML answer's title counts, so a private page shows its address.
- URLs stay out of the logs, as logs get shared.

Without `init` (tests) nothing is fetched.

## Changing things

- What's safe to request: `target`, with `local_and_odd_links_are_never_fetched` and `queries_are_never_sent`.
- Another thing to show: `Head` in `html.rs`, `Page`, the cache's `Entry`, `LinkPreview`, then `titled` in `markdown`.

## Tests

Unit tests in each module but `lib.rs`; `fetch.rs` runs against a local server. `cargo test -p link_preview -- --ignored` asks a few real sites.
