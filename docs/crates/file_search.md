# file_search

Filename and path search, run by the [host](host.md) on its blocking pool for the file tree and the mention menu. All in `crates/file_search/src/lib.rs`: `find` walks a folder and gives `Matches`; `find_ending` gives the only file whose path ends in each of some paths, for the ones that chats name; `is_hidden` is also what the host's `files::list` uses.

- Every word must be in the relative path, ignoring case and slash direction. Matches on the file name rank above ones on the path; the ranking is in `find` and its helpers, with the tests that pin it.
- It walks the whole folder even past `LIMIT`, or the best matches could be missing. Only the best are kept.
- Skips `.git` and honors ignore files, outside a repository too, but not git's global ignore file.
- With `show_hidden`, `find` also gives ignored hidden files, like `.env`, since the file tree shows them. The walker can't, so `hidden_files` reads each folder it enters; what's in an ignored folder, hidden or not, stays out.
- `truncated` means more matches than `LIMIT`; `incomplete` that some folders couldn't be read.
- `cancelled` lets a caller stop early; the host does only for `find_ending`, after `FIND_TIME`. It then finds nothing, since a second match may not have been reached.
- `find_ending` skips hidden folders: agents keep copies of the repository in some, and every file would be there twice.

Tests: `cargo test -p file_search`.
