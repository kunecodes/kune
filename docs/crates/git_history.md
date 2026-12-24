# git_history

Two tabs in the right sidebar of [`app_shell`](app_shell.md). History: a repository's commits as a graph, one commit with its changes, and an overview of every project. Changes: the files that differ from the last commit or the default branch, or that the chat changed, with their diffs. Both only read: nothing here changes a repository. Git runs on the project's [host](host.md), so another device's repositories work the same way, and GitHub is only linked to, never asked.

## Map

- `src/view.rs`: `HistoryView`: which `Page` is open, whose repository it shows (`wanted`, `sync`), and the loading: `load`, `load_more`, `search`, `pick`, `pick_tips`. `Repository` is the one shown, `Log` its commits with their graph, `Loaded` anything asked of a host. `HistoryEvent` is what the shell has to do. `message` has the errors' words.
- `src/commits.rs`: `Page::Commits`: `repository_header` with the project menu (`repository_items`), the branch menu (`branch_items`), the `list` and its `row`s, `chips` for branches and tags, and `commit_items`, the commit's menu. Also what the pages share: `page`, `header`, `row_menu`, `copy_item`, `link_item`, `distance`.
- `src/changes.rs`: `ChangesView`, the Changes tab. `Scope` is what the files are compared with, `OpenDiff` a file whose diff shows.
- `src/files.rs`: `file_row`, `counts`, `total`: changed files as both tabs draw them.
- `src/graph.rs`: `rows` puts commits in lanes, `draw` paints one `Row`.
- `src/details.rs`: `Page::Commit`: `open_commit`, a list of the message and the files, `toggle_file` for a file's [`diff`](diff.md), and `file_items`, the file's menu.
- `src/repositories.rs`: `Page::Repositories`: `load_overview`, a row per project, and `activity`, its commits per week.
- `src/links.rs`: `GitHub`, the pages of a repository on github.com, and `pull_request`, the number at the end of a squashed commit's subject.

## How it works

**Which repository.** `sync` runs on every `Workspace` change. With `picked` it's that project's folder, without it the active tab's (`Workspace::active_files`), so a thread in a worktree shows the worktree's branch. A picked project that's gone is let go of.

**Loading.** `load` asks for the repository, its branches and as many commits as are listed already, so the list stays where it is. One load runs at a time; `stale` asks for another after it. What's shown stays until the new is in, and on an error. It runs when the `GitWatch` says HEAD moved, when a thread of the project changes and isn't running, on the host's snapshot, when the window becomes active, and from the refresh button.

**More commits.** Drawing rows near the end calls `load_more`. The graph is made again from all of them each time, as a lane may go on into the next page. `Log::extend` drops commits it has, since new ones move the pages along.

**Searching.** The host does it, for messages, authors and IDs, and gives the first ones only. Results are drawn without the graph: there are commits missing between them.

**The graph.** `rows` goes from the newest commit down and keeps, per lane, the ID it's waiting for. A commit takes the first lane that waits for it, and all others that do end in its dot. Its first parent goes on in the same lane, so a branch stays straight; other parents get lanes of their own. This needs children before their parents, which is how [`git`](git.md) lists them.

**Asking and adding.** "Ask in a new chat" is a `HistoryEvent::Ask` → `RightSidebar` → `Workbench` → `Workspace::new_thread_with_text`. "Add to chat" on a file is a `Mention`, which goes [the file viewer's way](../architecture.md#adding-a-file-to-the-chat).

**Which changes.** `ChangesView::sync` follows the active tab: its folder, and its thread for `Scope::LastTurn` and `Scope::Chat`. `wanted` turns the `Scope` into the `ChangesScope` to ask for, or into nothing to compare. The last turn is the last finished one, and shows nothing if that changed no files. The chat goes from the start of its first turn that changed files to the end of the last such one (`ThreadStore::changed_turns`), so what others did in that folder in between is in it too.

**Loading changes.** Everything that may have changed the files only sets `stale`. `load_if_stale` runs from `render` and `read_if_stale` from `row`, so a hidden tab runs no git and "Expand all" reads only the diffs on screen. `show` puts new files in the list without moving it and marks the open diffs stale; `OpenDiff::set` keeps the diff there is if the texts are the same, with its selection. Another scope starts over, with everything closed.

**The pinned name.** `pinned` draws the row of the file at the top of the list again, over it, once that's scrolled into its diff. Closing it there scrolls back to its row (`top_row_whole`).

## Changing things

- **An item in a menu**: `commit_items`, `file_items`, or the `menu` in `repository_row`. `on` wraps a handler that needs the view.
- **Another page**: a `Page` variant, its arm in `HistoryView::render`, and a way back in `key_down`.
- **Another scope for changes**: a `Scope` variant and its arms, `ChangesScope` in [`protocol`](protocol.md) and `changes.rs` in [`host`](host.md).
- **Another site than GitHub**: `GitHub::of` decides by the address. `GitRepository::url` is there for every remote on a server.
- **More about a commit**: `GitCommit` or `Reply::Commit` in [`protocol`](protocol.md), `log.rs` in [`git`](git.md), `history.rs` in [`host`](host.md).

## Gotchas

- HEAD's watch doesn't notice a push or a fetch, as those only change remote branches. That's why the window becoming active loads again.
- The view is in a cached one (see [`app_shell`](app_shell.md#gotchas)): whatever it shows from elsewhere has to be observed.
- A commit's files have paths from the repository's top, but a project may be a folder in it. `path_in_root` turns one into the other, and gives `None` for a file outside, which can't be opened.
- "Open file" opens the file as it is now, not as it was in the commit.
- So does "Open file" in the Changes tab, and a line added to the chat has its number from the end of the turn, for the scopes with turns.
- An `OpenDiff`'s `load` task is dropped from inside itself, too: clearing it has to be the last thing it does.
- Links to a commit that isn't pushed would lead nowhere, so they're disabled.
- `load_task` and `overview_task` are dropped from inside themselves when they're done, so nothing after that can wait.

## Tests

`cargo test -p git_history`: `src/tests.rs` lists, searches and opens commits of a real `Host` and repository, and needs `git` on `PATH`. `src/tests/changes.rs` does the same for the Changes tab, with turns of a `FakeHarness`. The lanes, the links and the order of branches are tested where they are.
