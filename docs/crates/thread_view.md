# thread_view

One open thread, or a new thread's draft, as a workspace tab: the timeline above, the composer below, both in a centered reading column (760px max, 20px side padding). With no items yet (a draft, or an empty thread), the composer sits in the middle instead (see [Start screen](#start-screen)).

```
┌───────────────────────────────────────────────┐
│ ✳ Fix the flaky test                          │  harness and thread title
│                       ╭─────────────────────╮ │
│                       │ Fix the flaky test  │ │  user: right-aligned bubble
│                       ╰─────────────────────╯ │
│ Worked for 1m 5s ›                            │  a finished turn's work, folded
│ ───────────────────────────────────────────── │
│ The reconnect test races the backoff timer…   │  assistant: full width
│ ⧉                                             │  footer: copy the answer
│ ◎ Explored 3 files, 1 search                  │  read-only calls, folded
│ ✎ Edited client.rs +12 −3                     │  tool call: icon, verb, target, notes
│ ▣ Running cargo test -p client            4s  │  live: the verb shimmers
│   │ test reconnects ... ok                    │  a running command's last lines
│ ⚠ API error: overloaded                       │  error: red banner
│ ⠿ Working 12s                                 │  while the turn runs
│                      [↓]                      │  jump to bottom
│ ● Connection lost. Reconnecting…              │  only while not connected
│ ╭───────────────────────────────────────────╮ │
│ │ Message                                   │ │
│ │                                     [↑]  │ │  send, or stop during a turn
│ ╰───────────────────────────────────────────╯ │
│           ✳ Opus 4.5  High  ⊡ Supervised  ◔   │  footer: model, effort, access, context
└───────────────────────────────────────────────┘
```

## API

- `thread_view::init(cx)`: calls `model_picker::init` and registers the `Interrupt` and `CycleAccess` commands. Call once at startup, after `keymap::init`. `StopSession`, `AllowApproval`, `AllowApprovalForSession` and `DenyApproval` are actions the view handles but not commands: they have no shortcut and don't show in the palette or settings.
- `ThreadView::new(thread_id, window, cx)`: opens the thread's `ThreadStore` with `Client::open_thread` and holds it, so the view keeps the thread's stream subscribed until it's dropped (see [client](client.md#threadstore)).
- Each view keeps the `Client` of its host (`.client()`): `Client::for_thread` for a thread, `Client::for_project` for a draft, local or another device's (see [client](client.md#hosts)). Every request below goes to it, and the auto-title uses its host's harnesses. On another device's host, `@` types a plain `@`: files are searched on this device's disk.
- `ThreadView::draft(project_id, harness, worktree, window, cx)`: a new thread that doesn't exist yet (see [Drafts](#drafts)).
- `.target() -> ThreadTarget` (`Draft(ProjectId)` or `Thread(ThreadId)`), `.thread_id() -> Option<ThreadId>`, `.store() -> Option<&Entity<ThreadStore>>`; `None` while a draft.
- Emits `ThreadViewEvent::Created { project_id, thread_id }` when a draft becomes its thread.
- `.focus_composer(window, cx)`: focuses the composer.
- Implements `Focusable`; its root has the `ThreadView` key context, and the composer is inside it.
- `ThreadStatusIcon::new(ThreadStatus)`: the status at icon size (14px), shared by the tabs and the sidebar: the turn status row's `DotSpinner` while running (wave) or awaiting approval (breathe), a red dot after an error, and when idle the harness's mark (`ui::harness_icon`) if `.harness(HarnessId)` was given and has one, else a muted chat bubble.

| Action | Label | Description | Group | Default |
| --- | --- | --- | --- | --- |
| `Interrupt` | Stop | Stops the running turn | Threads | `escape` (in `ThreadView`) |
| `CycleAccess` | Switch access | Switches what the agent may do without asking | Threads | `shift-tab` (in `(ThreadView > TextInput) \|\| AppShell`: in the composer as deep as the input's own `shift-tab`, so it wins; elsewhere in the shell too, where other inputs' and dialogs' `shift-tab` still win) |

## Timeline

The harness icon and current thread title stay at the top left above the scrolling timeline. Long titles truncate to one line. Harnesses without a mark use the same chat bubble as the sidebar. The start screen has no header.

- A `gpui::list` over a `ListState::new(count, ListAlignment::Bottom, px(1024.))` with `FollowMode::Tail`: GPUI keeps the end in view while items grow, stops following when you scroll up, and starts again when you scroll back down. A `ui::Scrollbar` over the list gives it a draggable bar and eased wheel scrolling.
- `ThreadStoreEvent`s become list calls: `Reset` → `reset(len)`, `ItemsInserted { range }` → `splice(start..start, len)`, `ItemChanged { index }` → `splice(index..index + 1, 1)`. So a streaming message re-measures one row.
- A "jump to bottom" button (centered, 12px above the composer) shows while `is_scrolled_to_end()` is `Some(false)`; it turns tail-following back on. The list's scroll handler re-renders the view so the button keeps up. Sending a message also turns following back on.
- The list's entries are blocks (`blocks.rs`), not items: an item, a run of calls folded into one row, or a finished turn's "Worked for" header. `blocks(items, active_turn, interrupted_turns, open)` derives them; the view keeps the last ones and splices the list where they changed (`splice`: the unchanged blocks at both ends stay, except the block holding the first changed item and each changed block's neighbours, whose spacing depends on it). Store events only note the first changed item; the store's notify then syncs once. So a streaming message re-measures a row or two.
- Folding:
  - Back-to-back reads, searches and fetches fold into "Explored 3 files, 1 search" once they've all finished; back-to-back edits and writes are always one row ("Edited a.rs +3 −1  b.rs +12", at most 3 files then "+N"); back-to-back commands fold into "Ran 2 commands" (with "1 failed" in red, "1 denied" muted) once they've all finished. So a call that's running is always its own row. Anything else in between ends a run.
  - A finished turn (not the active one) with tool calls or reasoning before its last assistant message folds that work behind "Worked for 1m 5s": the turn's time from its first item to the last one finishing (`completed_at`), or "Worked" under a second. Muted 13px text and a caret, ruled off below; a click opens it, and the work shows flat under the rule, then the answer. The user's message, a compaction right after it, and anything after the answer stay in view. A turn with no answer (interrupted) doesn't fold.
  - What's open is kept per `Fold`: an item, a run (by its first item) or a turn.
- Opening and closing animate (`motion.rs`): over 180ms (ease-out quint) a body's height grows from 0 to its natural height, or shrinks back, fading with it, and the caret turns with it. The body is laid out whole inside a clipped box and measured each frame with a `canvas`; an opening shows nothing until it's measured, a closing shows it whole. A closing fold keeps its body (and a "Worked for" fold its rows) until its motion ends, when a timer settles it and the list re-measures. A "Worked for" fold's rows each grow on their own. A click mid-way turns the motion around from where it is. While anything moves the view asks for a frame each frame; with reduce motion nothing animates.
- Rows: tool calls, runs and reasoning are 26px lines that sit flush against each other; other rows get 6px above and below (12px between two), 20px at the ends.
  - User message: a right-aligned bubble (`raised`, no border, 12px corners, at most 80% wide), selectable text with 21px lines (see [Selection](#selection)). Adjacent text blocks are joined by newlines. Inline images show as `[image]`. File references sit inline as the same icon and filename pills as in the composer, a message starting with a known command's `/name` shows it as the command's pill (`command_menu::leading`), and its skills (`$name`) as skill pills. Both selection and message copy keep the full `@relative/path`. For messages without file references, the view also recognizes whitespace-delimited paths such as `@.gitignore` or `@src/main.rs`. Its attachments show above the bubble, right-aligned and wrapping, at most 80% wide (see [Attachments](#attachments)); a message with only attachments has no bubble and no copy button.
    - Taller than 6 lines, it's cut to 6 with a fade at the bottom and a muted "Show more" and chevron under it; a click opens it (`Fold::Item`, animated like the other folds: the height eases to its natural height, the fade goes, the chevron turns) and it says "Show less". The text is laid out whole and measured each frame (`Measured::Message`); until then it's cut to 6 lines anyway, and a change in whether it's long re-renders the view on the next frame.
    - Hovering its row (the view keeps which, `hovered_message`) fades in a ghost `Small` copy button left of the bubble, at its bottom, on a critically damped spring (`with_spring`, stiffness 900, damping 60, the `ui` toggles' spring; about 150ms), and fades it out after: it copies the message's text, with the same check and "Copied" as the answer footer.
  - Footer (`Block::Footer`, after a finished turn's answer: its assistant messages after the last bit of work, if any say something): a row of actions under the answer, 8px below it. For now one ghost `Small` copy button (5px left of the column so its icon lines up with the text) that copies the answer's messages, trimmed and joined by blank lines; it shows a check and "Copied" for 1.5s.
  - Assistant message: full-width [markdown](markdown.md) in `text`, with a muted "Failed" under it on failure.
  - Interrupted turns end with an "Interrupted" divider using the same spacing as compaction and a 12px stop icon. It follows the copy footer when present and also appears if no text arrived. A stopped compaction keeps its own divider.
  - A line (`timeline.rs`, `Row`): a muted 14px icon, the verb, what it acted on, then notes at the end (12px, faint). On a line that opens, a caret takes the icon's place on hover and while open (rotated), always in the same spot. The target brightens on hover. The verb's tense is the status: "Running" (a `ui::Shimmer`) while in progress, "Ran" after; there's no spinner or check.
  - Tool call: verbs by kind (Running / Ran, Reading / Read, Editing / Edited, Writing / Wrote, Searching / Searched, Fetching / Fetched, Running agent / Ran agent, Asking / Asked, Calling / Called). Targets: a file as its folder (faint, relative to the thread's worktree or project folder) and name; a command's first line without a leading `cd … &&` ("+N lines" for more); a search pattern; a URL without its scheme; `mcp__server__tool` as "server · tool". Nothing is monospace in the line. Notes: a read's range ("L120–236"), an edit's or write's lines added and removed (a line diff of `old_string` → `new_string`, every edit of a `MultiEdit`; a write's content lines), a search's hits ("3 files", "no matches"), how long it took past 3s (ticking while it runs), "needs approval" (amber; "needs answer" for a question) while a pending approval points at it, "exit 101" / "failed" (red), "denied" ("skipped" for a question) or "stopped" (faint). A question call opens onto its questions (not monospace): each question, its options with the picked ones checked, and the user's own words quoted after them (from the `answers` the host keeps on its input; `tools::asked`), nothing checked if skipped, and the error under them if it failed otherwise.
  - Opening a tool call: a command shows a box (`surface`, 9px corners) with `$ command` and its output's last 24 lines, passes in green and failures in red (all red if it failed), and a footer with the failure and how long it took. Searches, fetches, agents and other tools show what they were asked (pattern, URL, prompt, or the input as JSON) over their output's first 24 lines. Reads don't open; edits and writes open only to say why they failed (diffs come later). While a command runs, its last 3 output lines show under its row, faint, without opening it.
  - Hovering a call shows a copy button at the line's end, over a fade in the background color: the path, command, pattern or URL.
  - A run opens onto its calls, each its own line (which can open too), indented behind a hairline.
  - Reasoning: a line with a brain icon, "Thinking" / "Thought" and a preview (the heading it opens with, the latest while live, else its first sentence). Click to show the text as markdown, muted, 12px and indented.
  - Status (`Block::Status`, the last block while a turn runs): a [`DotSpinner`](ui.md#dotspinner) in the glyph's place, a shimmering "Working", and the turn's elapsed time (faint, from `ActiveTurn::started_at`). It says "Thinking" once nothing in the turn is in progress and the tail (item count, last item and its status) hasn't changed for 2s, so the gap between two calls doesn't blink it. While an approval is pending: "Waiting for you", plain, with the dots breathing. A 1s ticker re-renders the view while a turn runs, so the time keeps going with reduced motion too.
  - Error: a red banner (danger at 10% with a 40% border) with a warning icon.
  - Compaction: a `ui::LabeledDivider` with the layers icon, 8px above and below: "Compacting…" shimmering while it runs, then "Compacted · 182k → 24k tokens" (the harness's count after, replaced by the next call's measurement; only the count before if there is neither), or "Compaction stopped" / "Couldn't compact".
  - Unknown kinds render nothing.
- Each message's `Markdown` is kept per item ID and updated with `set_source(text, status == InProgress)` when its row renders, so the deltas that arrive between two frames cost one parse of the message's tail. Collapsed reasoning isn't parsed. The cache is cleared on `Reset` and when a draft becomes its thread.

## Selection

- One [`TextSelection`](ui.md#textselection) over the whole timeline, kept in the view: the list sits in its area, and each block is a row (`render_row` calls `selection.row(ix)`). User messages, assistant messages and open reasoning (`render_markdown_in`) are its text, so a press anywhere in the timeline, margins and gaps included, starts at the nearest text, and a drag runs across messages. Tool calls, folds, footers and the status row aren't text; buttons and clickable rows keep their press (`keep_press`).
- A drag past the timeline's top or bottom edge scrolls it; dragging pauses tail-following.
- Copy (`secondary-c`, right-click menu) joins messages with a blank line; messages scrolled out of the list come from `row_text` (`timeline::user_text`, `markdown::plain_text`).
- Splicing the list remaps the selection's rows (a block kept in the spliced range keeps it; one that's gone clears it); `Reset` and a draft becoming its thread clear it.

## Composer

- Typing `@` at the start of the field or after whitespace opens the mention menu above the composer (`mention_menu.rs`). Tab cycles between All and Files while keeping the search field focused and its text intact. Escape or a click outside dismisses the menu without changing the draft. Backspace does the same when the search field is already empty.
  - Both tabs list files from the thread’s worktree or project root, using the project root for drafts. Typing filters filenames and relative paths with the same [search](file_search.md) as the file tree. Clearing the query lists files again. A muted “Files” heading sits above the scrolling results. Each row shows the file icon, filename and parent folder. Counts stay in sync with the visible results while a new search runs and show `500+` when truncated.
  - The first result starts selected. Up and Down wrap and scroll the selection into view. Click a file row or press Enter on the selected file to insert `@relative/path` followed by a space at the composer caret as one undoable edit. The menu closes and focus returns to the composer. While a search runs, previous rows ignore clicks and keys apply to the incoming results. With no matches, Enter leaves the menu open.
  - Picked files appear inline as pills with the file tree icon and filename, truncated at 220px. Each pill wraps, moves and deletes as one unit. Copy and send use the full `@relative/path` text. Pasted paths stay plain text. A failed send restores the pills along with the draft.
- Typing `/` with only whitespace before the caret opens the command menu above the composer (`command_menu.rs`, `CommandMenu`), built like the mention menu: its own search field ("Search commands"), then a row per command: its icon, `/name` and its description, muted and truncated. Names starting with the query come first, then names containing it (either case); a leading `/` in the query is ignored. Up and Down wrap, Enter or a click inserts the command as a pill at the caret (its icon and name, like a file's; the text is `/name` and a space) and refocuses the composer, so arguments can follow before sending. A command pill goes in the message as text, not a `FileRef`, and the harness runs it. Escape, a click outside, or backspace in an empty search closes it; with no matches Enter does nothing.
  - Commands are per harness (`command_menu::commands`), each with an icon: Claude Code has `/compact` (layers; only once the thread has items, not in a draft) and, in a draft too, `/init` (document), `/code-review` (code scan), `/simplify` (magic stick) and `/security-review` (shield keyhole). No aliases (`/review`) yet. A harness with no commands (or not known yet) gets a plain `/` typed instead.
- Typing `$` at the start or after whitespace opens the same menu for the harness's skills, when its `HarnessInfo` has `skills` (else a plain `$` is typed): "Search skills", "Loading skills…" until `Client::list_skills` for the thread's (or draft's) project answers ("Couldn’t load skills" if it fails, "No skills" with none), then a row per skill: a lightbulb icon, `$name`, its description, and "Personal" or "Project" at the end. Picking one inserts its pill (the text is `$name` and a space), which goes in the message as a `ContentBlock::Skill` (Claude Code gets `/name`). Since `$` is also just a dollar sign, escape or a click outside puts `$` and whatever was searched back in the composer ("costs $5"); backspace in an empty search drops it.
- A borderless, unfilled, `Large` multiline `TextInput` (1 to 12 rows, 6px side padding, "Ask anything") with `submit_on_enter`: enter sends, shift-enter adds a line. It sits in a `surface` box with 6px padding and a `border` border (`muted` at 60% while the input is focused). A mouse down anywhere in the box focuses the input.
- Two shapes (`composer.rs`, `Shape`):
  - One row, a capsule (23px corners): paperclip, the field, then the model trigger and the send button, all on one 32px row.
  - Two rows (14px corners): the field across the full width, its text lined up with the paperclip, and the controls as a toolbar under it (paperclip left, the rest right).
  - Two rows with attachments (they sit above the field), or once the text (or placeholder) has a newline, is wider on one line than the one-row field leaves it (`TextInput::line_width`), or that field would be under 128px. The deck's and the controls' widths are measured each frame with a `canvas`; until the deck is laid out it stays one row.
  - A change of shape animates over 200ms (ease-out quint; none with reduced motion), starting from where the last frame drew things, so a change mid-way turns around smoothly. The corners ease between the shapes; the controls' stay concentric (the box's radius less 7px, at most a circle). The deck shows through a frame anchored at its bottom whose height eases between the two shapes' heights, so the controls' row stays put while the top grows or shrinks, and the field is drawn offset from its new place, easing from where the old shape had it. The target heights and field positions are worked out (one row: 32px; two rows: `TextInput::height_at` the deck's width, plus 4px and the 32px toolbar), since the new shape isn't laid out yet on the frame it starts.
- Controls are 28px: the paperclip (ghost, "Attach files", opens the file picker; see [Attachments](#attachments)) and send.
- Under the composer, a footer row right-aligned, 4px from it and 4px in from its sides: the [model picker](#model-picker), the [access chip](#access) (8px corners) and the [context meter](#context-meter).
- Send (accent, arrow up) is `hover` with a muted arrow while there's neither text nor an attachment, while an attachment is still uploading or failed, while a send is in flight (spinner), and while a turn runs. Typing still works during a turn; the host refuses `SendMessage` then anyway.
- Sending clears the composer and calls `Client::send_message` with text blocks interleaved with a `FileRef` per picked file (project-relative path without the leading `@`) and an `Attachment` block per attachment. If that fails, the text and the attachments come back, unless something new was typed or attached meanwhile, and the error shows in red under the composer until the next send.
- While `active_turn` is set the button is Stop (accent, filled square), which calls `Client::interrupt`. Escape does the same; when no turn runs (and in a draft), escape passes on.
- `StopSession` calls `Client::stop_thread` while the thread has a session without `ended_at` (and passes on otherwise). The host ends the session, interrupting any turn, even if the agent ignores `Interrupt`.
- Auto-title: when the first user message is sent to a thread still titled `DEFAULT_THREAD_TITLE`, and the send succeeds, the text generation model writes its title (`Client::generate_text` with `title::title_prompt`: at most 4000 characters of the message, asking for 2 to 6 words) while the thread keeps the default title. The model is `settings.text_generation_model` while the host has that harness (available), else `settings.default_harness` with its default model. The answer is cleaned up (`title::clean_generated`: first line, no quotes, markdown, "Title:" or trailing period, cut like below).
  - A first message that is only a command (no other text or attachments) is titled with the command's `title` ("Set up CLAUDE.md" for `/init`), with nothing generated.
  - With no model, no text in the message, or the generation failing (logged), the title is the message's first non-blank line instead, cut to 60 characters at a word boundary (if that keeps at least 40) with "…"; a message with no text is titled from its first attachment's name.
  - The thread is renamed only if it still has the default title (not renamed by hand meanwhile). It runs on the app, not the view, so closing the tab doesn't lose it.

## Attachments

`attachments.rs`, after zeron's: files go to the host first, and the message carries them by host path.

- Three ways in, each attaching every file:
  - The paperclip: `cx.prompt_for_paths`, files only, several at once.
  - Dropping files anywhere on the view (`on_drop::<ExternalPaths>`). While files are dragged over it, an overlay covers the view, 12px in: `bg` at 85% under a 2px accent border at 50%, 16px corners, with a "Drop to attach" pill and a paperclip.
  - Pasting: `ui::Paste` on the view's root; the composer's `TextInput` passes it on when the clipboard holds files or no text. Pasted files attach like picked ones. A pasted image (with no text) becomes "Pasted image.png" ("Pasted image 2.png", … in the same draft). Models take PNG, JPEG, GIF and WebP, so a pasted image in another format (Windows pastes screenshots as BMP) is converted to PNG with the `image` crate.
  - Attaching focuses the composer.
- Each is a `Pending` (a local ID, name, size, preview, state: `Uploading`, `Ready(Attachment)`, `Failed(error)`). A file is read on the background executor (a folder, an unreadable file, or one over `MAX_ATTACHMENT` fails there), then `Client::upload_attachment` sends it. Picked files named png, jpg, jpeg, gif or webp, and pasted images, get a preview (`gpui::Image`) from their bytes.
- They show in a wrapping row above the field, 6px apart, centered vertically:
  - An image the host took as one: a 56px thumbnail (cover, 10px corners, `border` border), with a spinner over it at 50% `bg` while it uploads. Hovering it shows an 18px round remove button (an × on `bg` at 75%) 4px inside its top-right corner.
  - Anything else: a one-line pill, 30px tall and at most 200px wide (`raised`, `border` border, 8px corners): a muted file icon (a spinner while uploading), the name (small, truncated), the size (muted, XSmall), and an 18px × that shows on hover. A failed one has a red icon, "Failed" in red, a red border, and the error as its tooltip.
- The row's height is measured each frame (`Shape::measure_strip`) for the composer's shape and its morph.
- Sent: the timeline shows a message's `Attachment`s above its bubble, images as 96px thumbnails and other files as the same pills (without the ×), each with its name as a tooltip. Thumbnails come from the host (`Client::attachment_image`) the first time their row renders and are kept per view by path (`Thumbnail`: `Loading`, `Ready`, or `Failed`, which shows an image icon). An image sent from this view is seeded from its preview, so it doesn't load again.
- Viewing: clicking an image (in the composer or a sent one) opens a [`Lightbox`](ui.md#lightbox) on it. A sent image pages through every image sent in the thread, in order (loading any thumbnails not loaded yet, leaving out ones that failed); a composer image through the composer's images. Clicking a composer image's × removes it without opening. `.view_sent_image(path, cx)` (pub) opens it from code, and `.viewed_image()` is the shown index while it's open.

## Context meter

`context.rs`: once the thread's store has a `context()` (the harness reported one; never in a draft), a 14px [`ProgressRing`](ui.md#progressring) in a 28px slot in the footer, right of the access chip, shows how full the context window is: `muted`, `warning` from 80%, `danger` from 95%. Its tooltip is one line: "42% · 84.2k / 200k"; with no window known, an empty ring and "84.2k tokens". Counts read short (`999`, `42.1k`, `1.2M`); the percentage rounds down.

## Model picker

The [`model_picker`](model_picker.md) crate's `ModelPicker` with its slim chip, in the composer's footer left of the access chip, opening above it, right-aligned, 8px corners. Nothing shows while the harness is unknown (before the first snapshot). Closing it hands focus back to the composer.

- Each change calls `on_change` with the whole new config. A draft keeps it and creates its thread with it; a thread sends `Client::set_thread_config` (an error shows under the composer). The host restarts the thread's session with it at the next message.

## Access

`access.rs`: how much the agent may do without asking ([`Access`](protocol.md)), per thread in its config. The chip shows the config fitted to the harness, so a thread with no pick shows the harness's default (its first level, Supervised for Claude Code). Nothing shows while the harness is unknown or offers no levels.

| Level | Icon |
| --- | --- |
| Supervised | lock |
| Accept edits | pen |
| Auto | shield with a check |
| Full access | unlocked lock |

- The chip: icon and label, 13px, muted, brightening to `text` on hover. `hover` background on hover, none otherwise. The tooltip is the level's name with the `CycleAccess` keys.
- A click, or `CycleAccess` (`shift-tab`), goes to the harness's next level, wrapping; with one level the chip doesn't click. `.cycle_access(cx)` (pub, `false` with nowhere to go) does it; the app shell calls it on the active tab when focus is outside the view. Only the access changes in the config, through the same path as the model picker: a draft keeps it, a thread sends `Client::set_thread_config`, and the host passes it to a running session at once (mid-turn too), without restarting it.
- The level picked becomes `settings.default_access`, which a new draft starts with, so it lasts across restarts (a thread's own is stored with it on the host).
- Whatever changes it (a click, the keys, another client), the new level rises 6px into place and fades in over 220ms (ease-out quint; none with reduced motion).

## Approvals

- While the thread has pending approvals, the composer's [`Shelf`](ui.md#shelf) (tucked `composer::SHELF_TUCK`, the composer's row radius, behind it) shows the first one as a `ShelfItem`: an amber shield, its title, "1 of N" if there are others, its detail muted below, and Deny (ghost), Allow for session (outline) and Allow (accent). An approval with questions (`questions.rs`, `QuestionForm`) shows one question at a time instead: its header (or "Question") with a question mark icon, "1 of N" for several, the question, its options as rows (a radio, or a checkbox when several may be picked; label and muted description; click to pick), a "Something else…" input ("Your answer" with no options; enter goes on), and Skip (ghost), Back (outline, after the first) and Next / Submit (accent, disabled until the question has an answer). A single pick and typed words replace each other; a multi-select question takes both. Submit allows with the answers, Skip denies. The shelf is where other composer-side items go as they're built.
- Answering calls `Client::resolve_approval` for that approval. Its buttons stay disabled from the click until the approval is gone from the store (the host refuses a second answer anyway). If the request fails, they come back and the error shows under the composer.
- `AllowApproval`, `AllowApprovalForSession` and `DenyApproval` answer the shown approval the same way, and pass on when there is none; on questions only `DenyApproval` (skip) answers.
- The composer's Stop (and escape) still interrupts the turn, which denies the pending approval.

## Drafts

- New thread opens a draft, not a thread: nothing exists on the host yet, and closing the tab leaves nothing behind.
- The first send creates the thread: `Client::create_thread` with the draft's project, harness, `worktree` and model config (the default until picked) and the default title; the auto-title renames it once the message is sent. The view then opens the thread's store in place of the draft (the composer, its focus and the start screen stay), emits `Created`, and sends the message to it.
- If creating fails, the view stays a draft; the text comes back and the error shows. If the send fails after that, the thread stays, and the view is that thread.

## Start screen

- With no items, the composer is vertically centered (nudged up 64px), under the heading "What should we build in {project}?" ("What should we build?" if the project is unknown).
- Shown for drafts and for loaded threads with no items. A thread that was this view's draft also shows it while its store loads, so the switch doesn't flash a spinner. The first item moves the composer under the timeline.

## States

- Loading: a spinner while `is_loading()` (above the composer).
- Disconnected: a banner above the composer from `ConnectionStatus`: amber while connecting or reconnecting (with the attempt), red with the error when disconnected.

## Tests

- `title.rs`: unit tests for the auto-title, the title prompt and cleaning up a generated title.
- `blocks.rs`: which runs fold and when, a finished turn's "Worked" fold (closed and open) and answer footer, turns that don't fold, and where a splice starts and ends.
- `motion.rs`: a click mid-way turns a motion around without a jump.
- `attachments.rs`: sizes, pasted bitmaps becoming PNGs, which names get a preview.
- `tools.rs`: line diff counts (edits, `MultiEdit`, writes), commands without `cd`, notes from output (exit codes, denials, search hits, tones), paths under the root, MCP names, durations and thought previews.
- `tests/thread_view.rs`, against a real `Host` with a `FakeHarness`: a pasted image uploads (send waits for it) and goes with the message's text in a draft's first message (an `Attachment` of kind `Image` named "Pasted image.png", the bytes on the host, the thread titled from the text, the composer empty again); two sent images open in the viewer, right / left page between them (stopping at the ends) and escape closes it; typing and pressing enter in a thread streams the reply and titles the thread from the first message only; with the default harness set to the fake one, a draft's thread is created as "New thread" and renamed to the generated title, cleaned up; without a model, to the first line; a draft's first message creates the thread (titled from the message, with the draft's harness), emits `Created`, turns the view into the thread and streams the reply; with an asking harness, `DenyApproval` and `AllowApprovalForSession` answer the shown approval (tool `Failed`, then `Completed`) and the next turn doesn't ask; `CycleAccess` in a draft creates the thread on full access (no asking), and again sets the thread back to supervised (asking again).
- `command_menu.rs`: which commands a harness offers and when, a message's leading command, match order, Enter picking the selected command (no matches leave it open, backspace on an empty search closes it), and skills loading, then filtering, with escape handing back ` and the query. `tests/thread_view.rs`: with a harness without commands, `/` types as is; a picked skill goes with the message as a `Skill` block; escape leaves the `# thread_view

One open thread, or a new thread's draft, as a workspace tab: the timeline above, the composer below, both in a centered reading column (760px max, 20px side padding). With no items yet (a draft, or an empty thread), the composer sits in the middle instead (see [Start screen](#start-screen)).

```
┌───────────────────────────────────────────────┐
│ ✳ Fix the flaky test                          │  harness and thread title
│                       ╭─────────────────────╮ │
│                       │ Fix the flaky test  │ │  user: right-aligned bubble
│                       ╰─────────────────────╯ │
│ Worked for 1m 5s ›                            │  a finished turn's work, folded
│ ───────────────────────────────────────────── │
│ The reconnect test races the backoff timer…   │  assistant: full width
│ ⧉                                             │  footer: copy the answer
│ ◎ Explored 3 files, 1 search                  │  read-only calls, folded
│ ✎ Edited client.rs +12 −3                     │  tool call: icon, verb, target, notes
│ ▣ Running cargo test -p client            4s  │  live: the verb shimmers
│   │ test reconnects ... ok                    │  a running command's last lines
│ ⚠ API error: overloaded                       │  error: red banner
│ ⠿ Working 12s                                 │  while the turn runs
│                      [↓]                      │  jump to bottom
│ ● Connection lost. Reconnecting…              │  only while not connected
│ ╭───────────────────────────────────────────╮ │
│ │ Message                                   │ │
│ │                                     [↑]  │ │  send, or stop during a turn
│ ╰───────────────────────────────────────────╯ │
│           ✳ Opus 4.5  High  ⊡ Supervised  ◔   │  footer: model, effort, access, context
└───────────────────────────────────────────────┘
```

## API

- `thread_view::init(cx)`: calls `model_picker::init` and registers the `Interrupt` and `CycleAccess` commands. Call once at startup, after `keymap::init`. `StopSession`, `AllowApproval`, `AllowApprovalForSession` and `DenyApproval` are actions the view handles but not commands: they have no shortcut and don't show in the palette or settings.
- `ThreadView::new(thread_id, window, cx)`: opens the thread's `ThreadStore` with `Client::open_thread` and holds it, so the view keeps the thread's stream subscribed until it's dropped (see [client](client.md#threadstore)).
- `ThreadView::draft(project_id, harness, worktree, window, cx)`: a new thread that doesn't exist yet (see [Drafts](#drafts)).
- `.target() -> ThreadTarget` (`Draft(ProjectId)` or `Thread(ThreadId)`), `.thread_id() -> Option<ThreadId>`, `.store() -> Option<&Entity<ThreadStore>>`; `None` while a draft.
- Emits `ThreadViewEvent::Created { project_id, thread_id }` when a draft becomes its thread.
- `.focus_composer(window, cx)`: focuses the composer.
- Implements `Focusable`; its root has the `ThreadView` key context, and the composer is inside it.
- `ThreadStatusIcon::new(ThreadStatus)`: the status at icon size (14px), shared by the tabs and the sidebar: the turn status row's `DotSpinner` while running (wave) or awaiting approval (breathe), a red dot after an error, and when idle the harness's mark (`ui::harness_icon`) if `.harness(HarnessId)` was given and has one, else a muted chat bubble.

| Action | Label | Description | Group | Default |
| --- | --- | --- | --- | --- |
| `Interrupt` | Stop | Stops the running turn | Threads | `escape` (in `ThreadView`) |
| `CycleAccess` | Switch access | Switches what the agent may do without asking | Threads | `shift-tab` (in `(ThreadView > TextInput) \|\| AppShell`: in the composer as deep as the input's own `shift-tab`, so it wins; elsewhere in the shell too, where other inputs' and dialogs' `shift-tab` still win) |

## Timeline

The harness icon and current thread title stay at the top left above the scrolling timeline. Long titles truncate to one line. Harnesses without a mark use the same chat bubble as the sidebar. The start screen has no header.

- A `gpui::list` over a `ListState::new(count, ListAlignment::Bottom, px(1024.))` with `FollowMode::Tail`: GPUI keeps the end in view while items grow, stops following when you scroll up, and starts again when you scroll back down. A `ui::Scrollbar` over the list gives it a draggable bar and eased wheel scrolling.
- `ThreadStoreEvent`s become list calls: `Reset` → `reset(len)`, `ItemsInserted { range }` → `splice(start..start, len)`, `ItemChanged { index }` → `splice(index..index + 1, 1)`. So a streaming message re-measures one row.
- A "jump to bottom" button (centered, 12px above the composer) shows while `is_scrolled_to_end()` is `Some(false)`; it turns tail-following back on. The list's scroll handler re-renders the view so the button keeps up. Sending a message also turns following back on.
- The list's entries are blocks (`blocks.rs`), not items: an item, a run of calls folded into one row, or a finished turn's "Worked for" header. `blocks(items, active_turn, open)` derives them; the view keeps the last ones and splices the list where they changed (`splice`: the unchanged blocks at both ends stay, except the block holding the first changed item and each changed block's neighbours, whose spacing depends on it). Store events only note the first changed item; the store's notify then syncs once. So a streaming message re-measures a row or two.
- Folding:
  - Back-to-back reads, searches and fetches fold into "Explored 3 files, 1 search" once they've all finished; back-to-back edits and writes are always one row ("Edited a.rs +3 −1  b.rs +12", at most 3 files then "+N"); back-to-back commands fold into "Ran 2 commands" (with "1 failed" in red, "1 denied" muted) once they've all finished. So a call that's running is always its own row. Anything else in between ends a run.
  - A finished turn (not the active one) with tool calls or reasoning before its last assistant message folds that work behind "Worked for 1m 5s": the turn's time from its first item to the last one finishing (`completed_at`), or "Worked" under a second. Muted 13px text and a caret, ruled off below; a click opens it, and the work shows flat under the rule, then the answer. The user's message, a compaction right after it, and anything after the answer stay in view. A turn with no answer (interrupted) doesn't fold.
  - What's open is kept per `Fold`: an item, a run (by its first item) or a turn.
- Opening and closing animate (`motion.rs`): over 180ms (ease-out quint) a body's height grows from 0 to its natural height, or shrinks back, fading with it, and the caret turns with it. The body is laid out whole inside a clipped box and measured each frame with a `canvas`; an opening shows nothing until it's measured, a closing shows it whole. A closing fold keeps its body (and a "Worked for" fold its rows) until its motion ends, when a timer settles it and the list re-measures. A "Worked for" fold's rows each grow on their own. A click mid-way turns the motion around from where it is. While anything moves the view asks for a frame each frame; with reduce motion nothing animates.
- Rows: tool calls, runs and reasoning are 26px lines that sit flush against each other; other rows get 6px above and below (12px between two), 20px at the ends.
  - User message: a right-aligned bubble (`raised`, no border, 12px corners, at most 80% wide), selectable text with 21px lines (see [Selection](#selection)). Adjacent text blocks are joined by newlines. Inline images show as `[image]`. File references sit inline as the same icon and filename pills as in the composer, a message starting with a known command's `/name` shows it as the command's pill (`command_menu::leading`), and its skills (`$name`) as skill pills. Both selection and message copy keep the full `@relative/path`. For messages without file references, the view also recognizes whitespace-delimited paths such as `@.gitignore` or `@src/main.rs`. Its attachments show above the bubble, right-aligned and wrapping, at most 80% wide (see [Attachments](#attachments)); a message with only attachments has no bubble and no copy button.
    - Taller than 6 lines, it's cut to 6 with a fade at the bottom and a muted "Show more" and chevron under it; a click opens it (`Fold::Item`, animated like the other folds: the height eases to its natural height, the fade goes, the chevron turns) and it says "Show less". The text is laid out whole and measured each frame (`Measured::Message`); until then it's cut to 6 lines anyway, and a change in whether it's long re-renders the view on the next frame.
    - Hovering its row (the view keeps which, `hovered_message`) fades in a ghost `Small` copy button left of the bubble, at its bottom, on a critically damped spring (`with_spring`, stiffness 900, damping 60, the `ui` toggles' spring; about 150ms), and fades it out after: it copies the message's text, with the same check and "Copied" as the answer footer.
  - Footer (`Block::Footer`, after a finished turn's answer: its assistant messages after the last bit of work, if any say something): a row of actions under the answer, 8px below it. For now one ghost `Small` copy button (5px left of the column so its icon lines up with the text) that copies the answer's messages, trimmed and joined by blank lines; it shows a check and "Copied" for 1.5s.
  - Assistant message: full-width [markdown](markdown.md) in `text`, with a muted "Interrupted" or "Failed" under it if it didn't finish.
  - A line (`timeline.rs`, `Row`): a muted 14px icon, the verb, what it acted on, then notes at the end (12px, faint). On a line that opens, a caret takes the icon's place on hover and while open (rotated), always in the same spot. The target brightens on hover. The verb's tense is the status: "Running" (a `ui::Shimmer`) while in progress, "Ran" after; there's no spinner or check.
  - Tool call: verbs by kind (Running / Ran, Reading / Read, Editing / Edited, Writing / Wrote, Searching / Searched, Fetching / Fetched, Running agent / Ran agent, Asking / Asked, Calling / Called). Targets: a file as its folder (faint, relative to the thread's worktree or project folder) and name; a command's first line without a leading `cd … &&` ("+N lines" for more); a search pattern; a URL without its scheme; `mcp__server__tool` as "server · tool". Nothing is monospace in the line. Notes: a read's range ("L120–236"), an edit's or write's lines added and removed (a line diff of `old_string` → `new_string`, every edit of a `MultiEdit`; a write's content lines), a search's hits ("3 files", "no matches"), how long it took past 3s (ticking while it runs), "needs approval" (amber; "needs answer" for a question) while a pending approval points at it, "exit 101" / "failed" (red), "denied" ("skipped" for a question) or "stopped" (faint). A question call opens onto its questions (not monospace): each question, its options with the picked ones checked, and the user's own words quoted after them (from the `answers` the host keeps on its input; `tools::asked`), nothing checked if skipped, and the error under them if it failed otherwise.
  - Opening a tool call: a command shows a box (`surface`, 9px corners) with `$ command` and its output's last 24 lines, passes in green and failures in red (all red if it failed), and a footer with the failure and how long it took. Searches, fetches, agents and other tools show what they were asked (pattern, URL, prompt, or the input as JSON) over their output's first 24 lines. Reads don't open; edits and writes open only to say why they failed (diffs come later). While a command runs, its last 3 output lines show under its row, faint, without opening it.
  - Hovering a call shows a copy button at the line's end, over a fade in the background color: the path, command, pattern or URL.
  - A run opens onto its calls, each its own line (which can open too), indented behind a hairline.
  - Reasoning: a line with a brain icon, "Thinking" / "Thought" and a preview (the heading it opens with, the latest while live, else its first sentence). Click to show the text as markdown, muted, 12px and indented.
  - Status (`Block::Status`, the last block while a turn runs): a [`DotSpinner`](ui.md#dotspinner) in the glyph's place, a shimmering "Working", and the turn's elapsed time (faint, from `ActiveTurn::started_at`). It says "Thinking" once nothing in the turn is in progress and the tail (item count, last item and its status) hasn't changed for 2s, so the gap between two calls doesn't blink it. While an approval is pending: "Waiting for you", plain, with the dots breathing. A 1s ticker re-renders the view while a turn runs, so the time keeps going with reduced motion too.
  - Error: a red banner (danger at 10% with a 40% border) with a warning icon.
  - Compaction: a `ui::LabeledDivider` with the layers icon, 8px above and below: "Compacting…" shimmering while it runs, then "Compacted · 182k → 24k tokens" (the harness's count after, replaced by the next call's measurement; only the count before if there is neither), or "Compaction stopped" / "Couldn't compact".
  - Unknown kinds render nothing.
- Each message's `Markdown` is kept per item ID and updated with `set_source(text, status == InProgress)` when its row renders, so the deltas that arrive between two frames cost one parse of the message's tail. Collapsed reasoning isn't parsed. The cache is cleared on `Reset` and when a draft becomes its thread.

## Selection

- One [`TextSelection`](ui.md#textselection) over the whole timeline, kept in the view: the list sits in its area, and each block is a row (`render_row` calls `selection.row(ix)`). User messages, assistant messages and open reasoning (`render_markdown_in`) are its text, so a press anywhere in the timeline, margins and gaps included, starts at the nearest text, and a drag runs across messages. Tool calls, folds, footers and the status row aren't text; buttons and clickable rows keep their press (`keep_press`).
- A drag past the timeline's top or bottom edge scrolls it; dragging pauses tail-following.
- Copy (`secondary-c`, right-click menu) joins messages with a blank line; messages scrolled out of the list come from `row_text` (`timeline::user_text`, `markdown::plain_text`).
- Splicing the list remaps the selection's rows (a block kept in the spliced range keeps it; one that's gone clears it); `Reset` and a draft becoming its thread clear it.

## Composer

- Typing `@` at the start of the field or after whitespace opens the mention menu above the composer (`mention_menu.rs`). Tab cycles between All and Files while keeping the search field focused and its text intact. Escape or a click outside dismisses the menu without changing the draft. Backspace does the same when the search field is already empty.
  - Both tabs list files from the thread’s worktree or project root, using the project root for drafts. Typing filters filenames and relative paths with the same [search](file_search.md) as the file tree. Clearing the query lists files again. A muted “Files” heading sits above the scrolling results. Each row shows the file icon, filename and parent folder. Counts stay in sync with the visible results while a new search runs and show `500+` when truncated.
  - The first result starts selected. Up and Down wrap and scroll the selection into view. Click a file row or press Enter on the selected file to insert `@relative/path` followed by a space at the composer caret as one undoable edit. The menu closes and focus returns to the composer. While a search runs, previous rows ignore clicks and keys apply to the incoming results. With no matches, Enter leaves the menu open.
  - Picked files appear inline as pills with the file tree icon and filename, truncated at 220px. Each pill wraps, moves and deletes as one unit. Copy and send use the full `@relative/path` text. Pasted paths stay plain text. A failed send restores the pills along with the draft.
- Typing `/` with only whitespace before the caret opens the command menu above the composer (`command_menu.rs`, `CommandMenu`), built like the mention menu: its own search field ("Search commands"), then a row per command: its icon, `/name` and its description, muted and truncated. Names starting with the query come first, then names containing it (either case); a leading `/` in the query is ignored. Up and Down wrap, Enter or a click inserts the command as a pill at the caret (its icon and name, like a file's; the text is `/name` and a space) and refocuses the composer, so arguments can follow before sending. A command pill goes in the message as text, not a `FileRef`, and the harness runs it. Escape, a click outside, or backspace in an empty search closes it; with no matches Enter does nothing.
  - Commands are per harness (`command_menu::commands`), each with an icon: Claude Code has `/compact` (layers; only once the thread has items, not in a draft) and, in a draft too, `/init` (document), `/code-review` (code scan), `/simplify` (magic stick) and `/security-review` (shield keyhole). No aliases (`/review`) yet. A harness with no commands (or not known yet) gets a plain `/` typed instead.
- Typing `$` at the start or after whitespace opens the same menu for the harness's skills, when its `HarnessInfo` has `skills` (else a plain `$` is typed): "Search skills", "Loading skills…" until `Client::list_skills` for the thread's (or draft's) project answers ("Couldn’t load skills" if it fails, "No skills" with none), then a row per skill: a lightbulb icon, `$name`, its description, and "Personal" or "Project" at the end. Picking one inserts its pill (the text is `$name` and a space), which goes in the message as a `ContentBlock::Skill` (Claude Code gets `/name`). Since `$` is also just a dollar sign, escape or a click outside puts `$` and whatever was searched back in the composer ("costs $5"); backspace in an empty search drops it.
- A borderless, unfilled, `Large` multiline `TextInput` (1 to 12 rows, 6px side padding, "Ask anything") with `submit_on_enter`: enter sends, shift-enter adds a line. It sits in a `surface` box with 6px padding and a `border` border (`muted` at 60% while the input is focused). A mouse down anywhere in the box focuses the input.
- Two shapes (`composer.rs`, `Shape`):
  - One row, a capsule (23px corners): paperclip, the field, then the model trigger and the send button, all on one 32px row.
  - Two rows (14px corners): the field across the full width, its text lined up with the paperclip, and the controls as a toolbar under it (paperclip left, the rest right).
  - Two rows with attachments (they sit above the field), or once the text (or placeholder) has a newline, is wider on one line than the one-row field leaves it (`TextInput::line_width`), or that field would be under 128px. The deck's and the controls' widths are measured each frame with a `canvas`; until the deck is laid out it stays one row.
  - A change of shape animates over 200ms (ease-out quint; none with reduced motion), starting from where the last frame drew things, so a change mid-way turns around smoothly. The corners ease between the shapes; the controls' stay concentric (the box's radius less 7px, at most a circle). The deck shows through a frame anchored at its bottom whose height eases between the two shapes' heights, so the controls' row stays put while the top grows or shrinks, and the field is drawn offset from its new place, easing from where the old shape had it. The target heights and field positions are worked out (one row: 32px; two rows: `TextInput::height_at` the deck's width, plus 4px and the 32px toolbar), since the new shape isn't laid out yet on the frame it starts.
- Controls are 28px: the paperclip (ghost, "Attach files", opens the file picker; see [Attachments](#attachments)) and send.
- Under the composer, a footer row right-aligned, 4px from it and 4px in from its sides: the [model picker](#model-picker), the [access chip](#access) (8px corners) and the [context meter](#context-meter).
- Send (accent, arrow up) is `hover` with a muted arrow while there's neither text nor an attachment, while an attachment is still uploading or failed, while a send is in flight (spinner), and while a turn runs. Typing still works during a turn; the host refuses `SendMessage` then anyway.
- Sending clears the composer and calls `Client::send_message` with text blocks interleaved with a `FileRef` per picked file (project-relative path without the leading `@`) and an `Attachment` block per attachment. If that fails, the text and the attachments come back, unless something new was typed or attached meanwhile, and the error shows in red under the composer until the next send.
- While `active_turn` is set the button is Stop (accent, filled square), which calls `Client::interrupt`. Escape does the same; when no turn runs (and in a draft), escape passes on.
- `StopSession` calls `Client::stop_thread` while the thread has a session without `ended_at` (and passes on otherwise). The host ends the session, interrupting any turn, even if the agent ignores `Interrupt`.
- Auto-title: when the first user message is sent to a thread still titled `DEFAULT_THREAD_TITLE`, and the send succeeds, the text generation model writes its title (`Client::generate_text` with `title::title_prompt`: at most 4000 characters of the message, asking for 2 to 6 words) while the thread keeps the default title. The model is `settings.text_generation_model` while the host has that harness (available), else `settings.default_harness` with its default model. The answer is cleaned up (`title::clean_generated`: first line, no quotes, markdown, "Title:" or trailing period, cut like below).
  - A first message that is only a command (no other text or attachments) is titled with the command's `title` ("Set up CLAUDE.md" for `/init`), with nothing generated.
  - With no model, no text in the message, or the generation failing (logged), the title is the message's first non-blank line instead, cut to 60 characters at a word boundary (if that keeps at least 40) with "…"; a message with no text is titled from its first attachment's name.
  - The thread is renamed only if it still has the default title (not renamed by hand meanwhile). It runs on the app, not the view, so closing the tab doesn't lose it.

## Attachments

`attachments.rs`, after zeron's: files go to the host first, and the message carries them by host path.

- Three ways in, each attaching every file:
  - The paperclip: `cx.prompt_for_paths`, files only, several at once.
  - Dropping files anywhere on the view (`on_drop::<ExternalPaths>`). While files are dragged over it, an overlay covers the view, 12px in: `bg` at 85% under a 2px accent border at 50%, 16px corners, with a "Drop to attach" pill and a paperclip.
  - Pasting: `ui::Paste` on the view's root; the composer's `TextInput` passes it on when the clipboard holds files or no text. Pasted files attach like picked ones. A pasted image (with no text) becomes "Pasted image.png" ("Pasted image 2.png", … in the same draft). Models take PNG, JPEG, GIF and WebP, so a pasted image in another format (Windows pastes screenshots as BMP) is converted to PNG with the `image` crate.
  - Attaching focuses the composer.
- Each is a `Pending` (a local ID, name, size, preview, state: `Uploading`, `Ready(Attachment)`, `Failed(error)`). A file is read on the background executor (a folder, an unreadable file, or one over `MAX_ATTACHMENT` fails there), then `Client::upload_attachment` sends it. Picked files named png, jpg, jpeg, gif or webp, and pasted images, get a preview (`gpui::Image`) from their bytes.
- They show in a wrapping row above the field, 6px apart, centered vertically:
  - An image the host took as one: a 56px thumbnail (cover, 10px corners, `border` border), with a spinner over it at 50% `bg` while it uploads. Hovering it shows an 18px round remove button (an × on `bg` at 75%) 4px inside its top-right corner.
  - Anything else: a one-line pill, 30px tall and at most 200px wide (`raised`, `border` border, 8px corners): a muted file icon (a spinner while uploading), the name (small, truncated), the size (muted, XSmall), and an 18px × that shows on hover. A failed one has a red icon, "Failed" in red, a red border, and the error as its tooltip.
- The row's height is measured each frame (`Shape::measure_strip`) for the composer's shape and its morph.
- Sent: the timeline shows a message's `Attachment`s above its bubble, images as 96px thumbnails and other files as the same pills (without the ×), each with its name as a tooltip. Thumbnails come from the host (`Client::attachment_image`) the first time their row renders and are kept per view by path (`Thumbnail`: `Loading`, `Ready`, or `Failed`, which shows an image icon). An image sent from this view is seeded from its preview, so it doesn't load again.
- Viewing: clicking an image (in the composer or a sent one) opens a [`Lightbox`](ui.md#lightbox) on it. A sent image pages through every image sent in the thread, in order (loading any thumbnails not loaded yet, leaving out ones that failed); a composer image through the composer's images. Clicking a composer image's × removes it without opening. `.view_sent_image(path, cx)` (pub) opens it from code, and `.viewed_image()` is the shown index while it's open.

## Context meter

`context.rs`: once the thread's store has a `context()` (the harness reported one; never in a draft), a 14px [`ProgressRing`](ui.md#progressring) in a 28px slot in the footer, right of the access chip, shows how full the context window is: `muted`, `warning` from 80%, `danger` from 95%. Its tooltip is one line: "42% · 84.2k / 200k"; with no window known, an empty ring and "84.2k tokens". Counts read short (`999`, `42.1k`, `1.2M`); the percentage rounds down.

## Model picker

The [`model_picker`](model_picker.md) crate's `ModelPicker` with its slim chip, in the composer's footer left of the access chip, opening above it, right-aligned, 8px corners. Nothing shows while the harness is unknown (before the first snapshot). Closing it hands focus back to the composer.

- Each change calls `on_change` with the whole new config. A draft keeps it and creates its thread with it; a thread sends `Client::set_thread_config` (an error shows under the composer). The host restarts the thread's session with it at the next message.

## Access

`access.rs`: how much the agent may do without asking ([`Access`](protocol.md)), per thread in its config. The chip shows the config fitted to the harness, so a thread with no pick shows the harness's default (its first level, Supervised for Claude Code). Nothing shows while the harness is unknown or offers no levels.

| Level | Icon |
| --- | --- |
| Supervised | lock |
| Accept edits | pen |
| Auto | shield with a check |
| Full access | unlocked lock |

- The chip: icon and label, 13px, muted, brightening to `text` on hover. `hover` background on hover, none otherwise. The tooltip is the level's name with the `CycleAccess` keys.
- A click, or `CycleAccess` (`shift-tab`), goes to the harness's next level, wrapping; with one level the chip doesn't click. `.cycle_access(cx)` (pub, `false` with nowhere to go) does it; the app shell calls it on the active tab when focus is outside the view. Only the access changes in the config, through the same path as the model picker: a draft keeps it, a thread sends `Client::set_thread_config`, and the host passes it to a running session at once (mid-turn too), without restarting it.
- The level picked becomes `settings.default_access`, which a new draft starts with, so it lasts across restarts (a thread's own is stored with it on the host).
- Whatever changes it (a click, the keys, another client), the new level rises 6px into place and fades in over 220ms (ease-out quint; none with reduced motion).

## Approvals

- While the thread has pending approvals, the composer's [`Shelf`](ui.md#shelf) (tucked `composer::SHELF_TUCK`, the composer's row radius, behind it) shows the first one as a `ShelfItem`: an amber shield, its title, "1 of N" if there are others, its detail muted below, and Deny (ghost), Allow for session (outline) and Allow (accent). An approval with questions (`questions.rs`, `QuestionForm`) shows one question at a time instead: its header (or "Question") with a question mark icon, "1 of N" for several, the question, its options as rows (a radio, or a checkbox when several may be picked; label and muted description; click to pick), a "Something else…" input ("Your answer" with no options; enter goes on), and Skip (ghost), Back (outline, after the first) and Next / Submit (accent, disabled until the question has an answer). A single pick and typed words replace each other; a multi-select question takes both. Submit allows with the answers, Skip denies. The shelf is where other composer-side items go as they're built.
- Answering calls `Client::resolve_approval` for that approval. Its buttons stay disabled from the click until the approval is gone from the store (the host refuses a second answer anyway). If the request fails, they come back and the error shows under the composer.
- `AllowApproval`, `AllowApprovalForSession` and `DenyApproval` answer the shown approval the same way, and pass on when there is none; on questions only `DenyApproval` (skip) answers.
- The composer's Stop (and escape) still interrupts the turn, which denies the pending approval.

## Drafts

- New thread opens a draft, not a thread: nothing exists on the host yet, and closing the tab leaves nothing behind.
- The first send creates the thread: `Client::create_thread` with the draft's project, harness, `worktree` and model config (the default until picked) and the default title; the auto-title renames it once the message is sent. The view then opens the thread's store in place of the draft (the composer, its focus and the start screen stay), emits `Created`, and sends the message to it.
- If creating fails, the view stays a draft; the text comes back and the error shows. If the send fails after that, the thread stays, and the view is that thread.

## Start screen

- With no items, the composer is vertically centered (nudged up 64px), under the heading "What should we build in {project}?" ("What should we build?" if the project is unknown).
- Shown for drafts and for loaded threads with no items. A thread that was this view's draft also shows it while its store loads, so the switch doesn't flash a spinner. The first item moves the composer under the timeline.

## States

- Loading: a spinner while `is_loading()` (above the composer).
- Disconnected: a banner above the composer from `ConnectionStatus`: amber while connecting or reconnecting (with the attempt), red with the error when disconnected.

## Tests

- `title.rs`: unit tests for the auto-title, the title prompt and cleaning up a generated title.
- `blocks.rs`: which runs fold and when, a finished turn's "Worked" fold (closed and open) and answer footer, turns that don't fold, and where a splice starts and ends.
- `motion.rs`: a click mid-way turns a motion around without a jump.
- `attachments.rs`: sizes, pasted bitmaps becoming PNGs, which names get a preview.
- `tools.rs`: line diff counts (edits, `MultiEdit`, writes), commands without `cd`, notes from output (exit codes, denials, search hits, tones), paths under the root, MCP names, durations and thought previews.
- `tests/thread_view.rs`, against a real `Host` with a `FakeHarness`: a pasted image uploads (send waits for it) and goes with the message's text in a draft's first message (an `Attachment` of kind `Image` named "Pasted image.png", the bytes on the host, the thread titled from the text, the composer empty again); two sent images open in the viewer, right / left page between them (stopping at the ends) and escape closes it; typing and pressing enter in a thread streams the reply and titles the thread from the first message only; with the default harness set to the fake one, a draft's thread is created as "New thread" and renamed to the generated title, cleaned up; without a model, to the first line; a draft's first message creates the thread (titled from the message, with the draft's harness), emits `Created`, turns the view into the thread and streams the reply; with an asking harness, `DenyApproval` and `AllowApprovalForSession` answer the shown approval (tool `Failed`, then `Completed`) and the next turn doesn't ask; `CycleAccess` in a draft creates the thread on full access (no asking), and again sets the thread back to supervised (asking again).
- `command_menu.rs`: which commands a harness offers and when, a message's leading command, match order, Enter picking the selected command (no matches leave it open, backspace on an empty search closes it), and skills loading, then filtering, with escape handing back ` and the query.  and what was typed after it. `timeline.rs`: skill pills in order with the command and file pills.
- `access.rs`: cycling wraps, and needs two levels. `lib.rs`: `shift-tab` resolves to `CycleAccess` in the composer, the timeline, the sidebar and the shell, and to the text input's own outside the thread view.

## Not yet

- Diffs for edits and writes; a subagent's own timeline; showing an approval's full input (approvals move into the composer).
- Zooming in the image viewer; retrying a failed upload; inline mentions of attachments in the text; cleaning up the host's attachments; copying a single assistant message; selecting tool calls' text; extending a selection with shift+arrows.

## Dependencies

- `gpui`, `image` (PNG, BMP, TIFF: converting pasted images), `serde_json`, `tracing`
- [`assets`](assets.md), [`client`](client.md), [`file_search`](file_search.md), [`keymap`](keymap.md), [`markdown`](markdown.md), [`model_picker`](model_picker.md), [`protocol`](protocol.md), [`settings`](settings.md), [`theme`](theme.md), [`ui`](ui.md)
- Dev: `futures`, `gpui` (`test-support`), `tempfile`, [`host`](host.md), [`identity`](identity.md), [`settings`](settings.md) (`test-support`)
