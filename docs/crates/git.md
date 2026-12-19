# git

Runs the `git` CLI for the [host](host.md). No GPUI, and it knows nothing of the protocol, projects or threads: it takes a folder, and the host turns its answers into replies.

## API

- `run(cwd, args) -> Result<String, GitError>`: `git` in `cwd`; its stdout, trimmed.
- `toplevel(path) -> Result<PathBuf, GitError>`: the root of the work tree `path` is in, with native separators. Outside a repo it's `Failed`.
- `git_dir(path) -> Result<PathBuf, GitError>`: the work tree's own git folder, absolute (a linked worktree's is under the repo's `worktrees/`). Its `HEAD` changes with every switch.
- `head(path) -> Result<Head, GitError>`: `Head { branch, commit }`. `branch` is `None` on a detached HEAD, the short `commit` is `None` on a branch without one yet.
- `branches(path) -> Result<(Head, Vec<Branch>), GitError>`: the local branches, then the remotes' that have no local one, each last committed to first. `Branch { name, remote, committed_at, elsewhere }`: `name` is short (`main`, `origin/topic`), `committed_at` in Unix seconds, `elsewhere` says another work tree has it checked out, so git won't switch to it here.
- `switch(path, name)` (a local branch, `--no-guess`), `track(path, name)` (a remote's, making the local one that tracks it), `create(path, name)` (a new one from HEAD, and to it). Uncommitted changes come along, as `git switch` does it: it refuses when they'd be overwritten. Names that are empty or start with `-` are refused before git sees them.
- `GitError`: `Spawn` (git couldn't be started, e.g. it isn't installed), `Failed { args, stderr }` or `BranchName`. `.message()` is what to show the user, always one short line: what to do about the usual refusals ("Commit or stash your changes first", "Finish the merge first"), or else the first line of git's own without its `error:` prefix. The whole output is in the error's `Display`.

`GIT_TERMINAL_PROMPT=0`, so git fails instead of waiting for a password nobody sees, and `LC_ALL=C`, since `.message()` goes by git's English. It uses `tokio::process` with `kill_on_drop`, so dropping the future stops git, and `CREATE_NO_WINDOW` on Windows so no console window flashes. Call it from a tokio runtime.

## Tests

Unit tests: `toplevel` from a subdirectory (native separators), failing outside a repo; the head of an unborn branch and a detached one; listing, creating, switching and tracking branches, one checked out in another work tree, and what's refused, with what `.message()` says about it. They need `git` on `PATH`.

## Dependencies

- `thiserror`, `tokio` (`process`)
- Dev: `tempfile`, `tokio` (`macros`, `rt`)
