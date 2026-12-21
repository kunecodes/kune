# project_picker

The composer's chip with a thread's project and branch, and its device when it's another one, and a draft's card to change the device, project, checkout (the folder itself or a new worktree) and branch. Built by `ThreadView::project_picker` in [`thread_view`](thread_view.md), which owns what the picks change.

## Map

- `src/lib.rs`: all of the UI.
  - `ProjectPicker`: the builder. `Props` is this frame's input; `State` is kept per element ID with `use_keyed_state`.
  - `State::sync`: takes new props; on another folder it watches that one's git and starts over.
  - `State::card`, with `place_row` (device, project), `checkout_row`, `branch_list` and `branch_row`; `side_card` holds `device_list` or `project_list`.
  - `State::pick_device`, `pick_project`, `pick_branch`; `State::confirm` (enter) and `State::step` (arrows) act on whichever list has the keys, `side` or else the branches.
  - `State::locked`, `no_worktree` and `unusable`: why something can't be changed, for tooltips and notes.
  - `message`: an error as the card words it. `chip`: the trigger.
- `src/rows.rs`: the branch rows as pure functions. `branch_rows` (switching, with a row to create one), `base_rows` and `base_name` (what a worktree starts from), `matches` (the search).

## How it works

- **Props decide the mode.** Without `on_pick` (a started thread) the chip is disabled and only shows. With a `worktree` base the branches pick what the new worktree starts from, unless `no_worktree` says the folder can't have one; then it behaves as a plain checkout.
- **Branch on the chip:** `State::sync` calls `Client::watch_git`, so the chip follows the folder whoever switches it: this card, an agent or a terminal. For a worktree draft it shows `State::base` instead.
- **Listing:** opening calls `State::load` (`Client::list_branches`), and so does a git change while open. Old rows stay until the answer comes.
- **Switching:** `pick_branch` calls `Client::switch_branch` or `Client::create_branch`. Success closes the card and calls `on_switched`, where `ThreadView` forgets the agent it had started early, as the host ended it. A refusal shows at the card's top and reloads the list. For a worktree base nothing is switched; `on_base` gets the name.
- **Moving:** `pick_project` calls `on_pick` (`ThreadView::move_draft`) and leaves the card open for a branch. `pick_device` goes to the project of the same name there, or its first.

## Changing things

- Another row in the card: `State::card`, plus `branch_room`, which counts the fixed rows to work out how many branches fit. If it has choices, add a `Place` and follow it through `locked`, `show_side`, `confirm`, `step`, `next_place`, `side_rows` and `side_card`.
- Which branches show, or their order: `rows.rs` for the current or picked one first; the rest keep the host's order (`crates/host/src/branches.rs`, [`git`](git.md)).
- A new refusal: the text comes from the host; `message` shows only its first line.

## Gotchas

- Switching happens in the project folder itself, so every thread without a worktree moves along. That's why a worktree's base is picked without switching, and why a branch checked out elsewhere will do there but can't be switched to.
- Nothing in the card may move or resize while picking: choices open in the side card, and the list keeps its height.
- Keys and mouse move one shared highlight: what's lit is what enter picks.
- `NextPlace` binds in `ProjectPicker > TextInput`, as deep as the input's own `tab`, so it wins.
- The card handles outside clicks itself, as the side card is drawn outside the popover's panel.
- A host before 0.26 doesn't know branches and answers `ErrorCode::Unsupported`; the card asks to update it.

## Tests

`rows.rs` has unit tests for the rows. The card is tested where it's used: `the_project_picker_switches_branches_and_moves_the_draft` in `crates/thread_view/tests/thread_view.rs`, and `the_pickers_side_card_moves_from_row_to_row` in `crates/workspace/tests/hosts.rs`.
