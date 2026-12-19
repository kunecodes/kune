# link_preview

The title and icon of the pages agents link to: fetched from their sites, cached on disk, and handed to [`thread_view`](thread_view.md#link-previews), which gives them to [`markdown`](markdown.md#links) to draw.

## API

- `init(cx)` — call once at startup. Sets the global and starts 4 threads that fetch, so a message full of links doesn't fill GPUI's background pool. Without it (tests) nothing is ever fetched.
- `load(&url, cx) -> Option<Loading>` — a shared task with the link's `LinkPreview`; `None` without `init`. One per URL while the app runs, so asking again is free, except for a site that couldn't be reached, which is tried again the next time it's asked for.
- `loaded(&loading) -> Option<LinkPreview>` — it, if it's there already.
- `LinkPreview { title, icon }` — both `None` for a link that's never fetched and for a page without them. `title` is one line of at most 80 characters, without control, zero-width and text direction characters.
- `LinkIcon { image, lightness }` — at most 32px a side, padded to a square. `lightness` (0 to 1) is a mark's on a clear background, for telling when it would vanish on the theme's; `None` for an icon that fills its square.
- `preload(url, preview, cx)` (`test-support` feature) — a preview without fetching it.

## What's fetched

Fetching a link nobody clicked tells its site that, and whatever the URL holds. An agent can be talked into putting what it knows in one (which is why `markdown` never loads pictures from the web), so `fetch::target` limits it:

- Never fetched: links over 256 characters, with a user name or password, to an IP address, to a name without a dot or ending in `localhost`, `local`, `internal`, `lan`, `home`, `corp`, `test` or `arpa`, or that aren't `http(s)`.
- A link with a query (`?…`) is never requested. Only its site's `/favicon.ico` is, so it gets an icon but no title.
- The fragment is never sent (as in a browser).
- What's left is a path or a host name, which can still hold a little. `settings.link_previews` turns all of it off.

Requests carry no cookies and a generic user agent. Every connection, redirects' too, goes through `PublicResolver`, which drops addresses that aren't public (this machine, its network, link-local, shared and translated ones), so a name or a redirect can't lead there. That's also why proxy settings are ignored: a proxy would look names up itself. Behind one that's the only way out, links keep their address.

A page gets 10 s, 5 redirects and 512 KB, read up to `</head>`. Its title counts only from a 2xx answer in HTML, so a private page shows its address. A GitHub repository's is cut to `owner/name`. Text that isn't UTF-8 gives no title.

## Icons

From the page's `<link rel="icon">` and `apple-touch-icon`s: the smallest of at least 32px first, then ones that don't give a size, then the largest of the rest. The first two are tried, then `/favicon.ico`. PNG, ICO, JPEG, GIF, WebP and BMP up to 1024px a side and 512 KB, told apart by their bytes; SVGs are skipped, as they can refer to other files. One icon URL is fetched once per run, as links often share a site.

## Cache

`paths::link_previews_dir()`, a JSON file per link named by the SHA-256 of its URL (the URL isn't in it): title, icon as a PNG in base64, and when it was fetched. Used for 7 days, or one if there was neither a title nor an icon; after that it's fetched again, and the old one stays in use if the site can't be reached. Files older than 30 days are deleted at startup.

## Tests

`html`: titles (entities, spaces, comments, scripts and SVGs' own), icon order, pages cut off anywhere. `icon`: shrinking, padding, limits, lightness. `cache`: reading back, expiring, a broken file. `fetch`, against a local server every name leads to: title and icon, a redirect, error pages, files, queries never sent; which links and addresses are refused, and that the real agent won't connect to this machine. `cargo test -p link_preview -- --ignored` fetches a few real pages.

## Dependencies

- `gpui`, `ureq` with `rustls` (ring), `url`, `image`, `sha2`, `hex`, `base64`, `serde_json`, `futures`
- [`paths`](paths.md)
