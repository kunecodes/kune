# link_preview

The title and icon of pages agents link to, fetched on its own threads and cached on disk.

Fetching a link nobody clicked tells its site so, and an agent can be talked into putting what it knows in a URL. So:

- A link with a query is never requested; only its site's `/favicon.ico` is. Fragments are never sent.
- IP addresses, local names, credentials and links over 256 characters are never fetched.
- Every connection, redirects too, goes through `PublicResolver`, which drops non-public addresses. That's why proxy settings are ignored: a proxy would resolve names itself.
- SVG icons are skipped: they can refer to other files.
- `settings.link_previews` turns it all off. Without `init` (tests) nothing is fetched.
- Keep titles only from 2xx HTML, so a private page shows its address.
