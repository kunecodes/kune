# git

Runs the `git` CLI for the [host](host.md). Takes folders; knows nothing of the protocol, projects or threads.

## Map

Under `crates/git/src`:

- `lib.rs`: `run` (every command goes through it), `GitError` with `message()` and its `known` phrases, and branches: `toplevel`, `git_dir`, `head`, `branches`, `switch`, `track`, `create`. `committed`: a file as it is in the last commit. `status`: what differs from it, as a `Status` per path.
- `worktree.rs`: `slug`, `default_branch`, `add_worktree`, `restore_worktree`, `forget_worktree`, `is_clean`, `is_pushed`, `rename_branch`, `delete_branch`, `ignored_files`.

Used by the host's `branches.rs` (branch commands, the git stream), `files.rs`, `worktrees.rs`, and `commands.rs` (a project's root).

## Changing things

- A new operation is a function over `run`. Pass a branch name through `checked` first: it refuses empty ones and ones starting with `-`, which git would read as a flag.
- A refusal users should understand: add git's phrase and our line to `known`, with a test. `GitError::message()` is the one short line to show; `Display` has the full output.

## Gotchas

- Git runs with `LC_ALL=C`, since `known` matches its English, and `GIT_TERMINAL_PROMPT=0`, so it fails instead of waiting for a password.
- Call it from a tokio runtime; dropping the future stops git.
- `status` runs often and in the background, so it takes no locks: an agent's `git add` would fail on them.
- `head` asks for the full ref: the short one is ambiguous when a tag has the branch's name.
- `switch` doesn't guess: a name that's only on a remote is `track`'s.
- New worktrees don't track what they start from, or a push would go there.
- `default_branch` is the remote's version unless the local one has commits of its own.
- `forget_worktree` takes one folder rather than `prune`, which would forget the user's own missing ones too.
- `slug` is short because of Windows' path limit.
- `ignored_files` doesn't enter a folder that's ignored as a whole (`node_modules`), so a pattern can't match inside one.

## Tests

`cargo test -p git`: unit tests in both files on temporary repositories (`repo`, `git` helpers in `lib.rs`). Needs `git` on `PATH`.
