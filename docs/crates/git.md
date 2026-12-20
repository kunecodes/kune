# git

Runs the `git` CLI for the [host](host.md). Takes folders; knows nothing of the protocol, projects or threads.

- `GitError::message()` is the one short line to show users; the full output is in `Display`.
- Git runs with `LC_ALL=C`, since `message()` matches its English, and `GIT_TERMINAL_PROMPT=0`, so it fails instead of waiting for a password.
- New worktrees don't track what they start from, or a push would go there.
- Branch names that are empty or start with `-` are refused before git sees them.
- Call it from a tokio runtime; dropping the future stops git.
