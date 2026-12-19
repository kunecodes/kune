# project_picker

Where a thread works: a chip with its project and branch on the left of the composer's footer (see [thread_view](thread_view.md#composer)), and a card to change the device, project and branch. Nothing in the card moves or changes size: the branches are always there, and the devices and projects open beside it.

```
╭───────────────────────────────╮
│ ▭  This device       Device › │
│ ◆  kune             Project › │ ╭──────────────╮
│ ≋  Local checkout      Mode   │ │ ◆ kune     ✓ │
│ ⎇  Find or create a branch    │ │ ▣ website    │
│ ✓  main                    2h │ ╰──────────────╯
│    fix-reconnect           3d │
│    origin/topic            1w │
╰───────────────────────────────╯
 ◆ kune › ⎇ main
```

## API

- `project_picker::init(cx)`: binds the card's keys. Call once at startup (`thread_view::init` does).
- `ProjectPicker::new(id, client, root: FileRoot)` (a `RenderOnce`, its state kept per `id`): the folder at `root` on that client's host. Nothing shows while its project is unknown.
  - `.on_pick(|project: ProjectRef, window, cx| ...)`: lets another project be picked, on any device. Without it (a thread stays where it was started) the whole chip is disabled.
  - `.on_switched(|cx| ...)`: after the folder went to another branch from here.

## Behavior

- The chip: the project's icon and name, then the branch (the short commit on a detached HEAD; nothing outside a Git repository), with a small chevron between them. A draft on another device has that device's name in front. One button, `muted`, brightening to `text` with a `hover` background on hover or while open; 13px, 28px tall. Disabled it's dimmed, with a tooltip saying why, and only shows where the thread works. Names truncate at 180px, and sooner where the footer is short of room.
- The branch follows the folder (`Client::watch_git`), whoever switches it: the card, an agent, a terminal.
- Clicking the chip opens a [`Popover`](ui.md#popover) above it, 300px wide, with the branch search focused. Closing hands the focus back to the composer.
- The places: a 32px row each for the device, project and mode, an icon, the name and what it is, `muted`. A thin line joins their icons, down to the branch search's.
- Resting on the device or project for 160 ms, or clicking it, opens its choices in a 220px card beside the row (on the left without room on the right), the current one checked; clicking the row again closes it, except within 400 ms of the hover having opened it. Up to eight show before they scroll. Picking one closes it and the rows in the card change in place.
- A row with nothing else to pick (the only device, the only project) is `muted`, has no chevron and says why in its tooltip.
  - Devices: this one, then the others. Picking one goes to its project of the same name, or else its first. "Offline" and "No projects" ones can't be picked.
  - Projects: the device's, in the sidebar's order, the folder in a tooltip. With more than eight there's a search.
- Mode: always "Local checkout", `muted` and locked, until the host has worktrees.
- Branches, six rows of them whatever there is (fewer, at least two, where the window is too short above the chip): the current one, checked, first, then the other local ones and the remotes' (`origin/…`), each last committed to first, with how long ago that was. Branches checked out in another worktree are dimmed. They're listed on opening, and again when the folder's branch changes.
  - Picking one switches at once, in the folder itself: threads without a worktree share it, so they all move along. The row spins, then the card closes; picking the current one just closes it. If it's refused (changes that would be overwritten, an agent working there), the card stays with the reason at its top, in a line ("Commit or stash your changes first").
  - A search for a name no branch has ends with "Create “name”", from the current branch; spaces become `-`.
- Keys: up / down / page up / page down and enter are for the branches, or for the choices beside the card while they show. Tab opens the devices, then the projects, then closes them, skipping what can't be changed; escape closes them, then the card. Typing in the branch search closes them too. The mouse moves the same highlight as the keys, so one row is lit: the one enter picks.
- Motion (none with reduce motion on):
  - The side card fades in sliding 4px from the card over 140 ms and out over 100 ms, like the popover. Going between the device and the project it's one card: it moves to the other row and takes the new height over 200 ms, its choices fading in.
  - A name that changed (device, project, branch) fades in over 160 ms, in the chip and in the rows; so do the branches when they replace the spinner, which itself shows only after 160 ms, and an error.
  - The chip fades between enabled and disabled when a draft becomes a thread.
- A host older than 0.26 answers `Unsupported`: no branch in the chip, and "Update Kune on this device to switch branches" in the card.

## Tests

`rows.rs`: the order, filtering, when a name can be created, an unborn branch and a detached HEAD. The card itself is tested where it's used: [thread_view](thread_view.md#tests) on one host, [workspace](workspace.md) across two.

## Dependencies

- `gpui`
- [`client`](client.md), [`project_icon`](project_icon.md), [`protocol`](protocol.md), [`theme`](theme.md), [`ui`](ui.md)
