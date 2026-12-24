# git

Runs the `git` CLI for the [host](host.md). Takes folders; knows nothing of the protocol, projects or threads.

## Map

Under `crates/git/src`:

- `lib.rs`: `run` (every command goes through it or `run_with`, which takes another index and stdin), `GitError` with `message()` and its `known` phrases, and branches: `toplevel`, `git_dir`, `head`, `branches`, `switch`, `track`, `create`. `committed`: a file as it is in the last commit. `status`: what differs from it, as a `Status` per path.
- `log.rs`: history, read only. `repository`: HEAD, the remote's page (`remote_url`), how far it is from its upstream, and commits per week. `log` a page of commits from some `Tips`, `search_log`, `commit` (its message and files), `file_in_commit` (a file before and after it).
- `snapshot.rs`: `snapshot`, all files as they are now as a tree in the repository, without touching the user's index, branch or files. `keep_snapshot` names one under `refs/kune/checkpoints/`, `drop_snapshots` drops the names in a folder. `snapshot_changes` lists what differs between two kept ones, `file_in_snapshots` reads a file in both.
- `changes.rs`: the files as they are now against a commit, read only. `base`: where the branch left the default one (`Base`). `changes_since` lists what differs from a commit or the last one, new files included, `file_at` reads a file in it.
- `worktree.rs`: `slug`, `default_branch`, `add_worktree`, `restore_worktree`, `forget_worktree`, `is_clean`, `is_pushed`, `rename_branch`, `delete_branch`, `ignored_files`.

Used by the host's `branches.rs` (branch commands, the git stream), `files.rs`, `history.rs`, `changes.rs`, `worktrees.rs`, `checkpoints.rs`, and `commands.rs` (a project's root).

## Changing things

- A new operation is a function over `run`. Pass a branch name through `checked` first: it refuses empty ones and ones starting with `-`, which git would read as a flag.
- A refusal users should understand: add git's phrase and our line to `known`, with a test. `GitError::message()` is the one short line to show; `Display` has the full output.

## Gotchas

- Git runs with `LC_ALL=C`, since `known` matches its English, and `GIT_TERMINAL_PROMPT=0`, so it fails instead of waiting for a password.
- Call it from a tokio runtime; dropping the future stops git.
- `status` runs often and in the background, so it takes no locks: an agent's `git add` would fail on them.
- `head` asks for the full ref: the short one is ambiguous when a tag has the branch's name.
- `switch` doesn't guess: a name that's only on a remote is `track`'s.
- A commit's ID goes through `checked_id`, which takes only hex: git would read other text as a flag or a range.
- `log` runs with `--no-show-signature` and `--decorate=full`, as the user's config may change both, and `-z`, since names and subjects can have anything else in them.
- `mark_unpushed` passes the commits' IDs in parts (`IDS_AT_ONCE`), or a long list wouldn't fit in a command line on Windows. Without remote branches nothing counts as unpushed.
- `page` leaves out the user and password a remote's address can have: it's sent to other devices and opened in the browser.
- A branch is looked up by its full ref, as a tag may have its name.
- New worktrees don't track what they start from, or a push would go there.
- `default_branch` is the remote's version unless the local one has commits of its own.
- `base` compares the default branch itself with `origin/<it>`, as it would always be the same as itself.
- `forget_worktree` takes one folder rather than `prune`, which would forget the user's own missing ones too.
- `slug` is short because of Windows' path limit.
- `snapshot` works on a copy of the index, in a temporary folder in the git folder, so git reads only what changed since the user's was written. The copy needs the original's modification time: git looks closer at files changed at that moment or later, and would miss some otherwise.
- A snapshot leaves out ignored files, repositories inside the repository, and new files that can't be read or are over `MAX_NEW_FILE`. A new file that grows past that looks deleted.
- Snapshots are named as trees, not commits, or `git log --all` and other git apps would show them. One without a name is deleted by `git gc` in time.
- `ignored_files` doesn't enter a folder that's ignored as a whole (`node_modules`), so a pattern can't match inside one.

## Tests

`cargo test -p git`: unit tests in each file on temporary repositories (`repo`, `git` helpers in `lib.rs`). Needs `git` on `PATH`.
