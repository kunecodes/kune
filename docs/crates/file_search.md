# file_search

Filename and path search, run by the [host](host.md) on its blocking pool for the file tree and the mention menu.

- Skips `.git` and honors ignore files. Every word must be in the relative path, ignoring case and slash direction.
- `truncated` means more matches than `LIMIT`; `incomplete` that some folders couldn't be read.
