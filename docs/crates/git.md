# git

Runs the `git` CLI for the [host](host.md). No GPUI, and it knows nothing of the protocol, projects or threads: it takes a folder, and the host turns its answers into replies.

## API

- `run(cwd, args) -> Result<String, GitError>`: `git` in `cwd`; its stdout, trimmed.
- `toplevel(path) -> Result<PathBuf, GitError>`: the root of the work tree `path` is in, with native separators. Outside a repo it's `Failed`.
- `GitError`: `Spawn` (git couldn't be started, e.g. it isn't installed) or `Failed { args, stderr }`.

It uses `tokio::process` with `kill_on_drop`, so dropping the future stops git, and `CREATE_NO_WINDOW` on Windows so no console window flashes. Call it from a tokio runtime.

## Tests

Unit tests: `toplevel` from a subdirectory (native separators), failing outside a repo. They need `git` on `PATH`.

## Dependencies

- `thiserror`, `tokio` (`process`)
- Dev: `tempfile`, `tokio` (`macros`, `rt`)
