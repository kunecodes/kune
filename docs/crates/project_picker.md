# project_picker

The composer's chip with a thread's project and branch, and a draft's card to change device, project and branch. In a thread it's disabled and only shows them.

- Branches switch in the project folder itself, so every thread without a worktree moves along. A refusal shows in the card.
- The branch follows the folder (`Client::watch_git`), whoever switches it.
- The mode is locked to "Local checkout" until the host has worktrees.
- Nothing in the card may move or resize: choices open in a side card.
- Keys and mouse move one shared highlight: what's lit is what enter picks.
- A host before 0.26 answers `Unsupported`; the card asks to update it.
