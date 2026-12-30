# thread_view

What a workspace tab shows: a thread, a new thread's draft, or a subagent's read-only timeline. The timeline is above, the composer below. One entity, `ThreadView`, does all three; [`workspace`](workspace.md) makes and opens them. What happens past the client is in [architecture](../architecture.md).

## Map

`src/`, by concern:

- `lib.rs`: the actions (`Interrupt`, `SteerQueued`, `StopAndSendQueued`, `CycleAccess`, `AcceptSuggestion`, approvals), `init`, key contexts, exports.
- `thread_view.rs`: `ThreadView`, its state and all flows ([below](#inside-thread_viewrs)).

Timeline:

- `blocks.rs`: `blocks` derives the rows (`Block`) from items, `splice` says which changed. `Fold` and `Folds` are what's open. `run_kind`, `finished_turn`, `stays_in_view` and `is_plumbing` decide what folds or hides.
- `timeline.rs`: draws a block. `render_block` is the entry, `Timeline` the context it gets. `tool_call` is a call: its line (`tool_row`) and what that opens onto (`tool_body`), in a box under it. `live_output` is what's under a running command. `Row` is any one-line row, `cut_short` the "Show more" of long cards and messages. Messages are `user_message`, `assistant_message`, `reasoning`. `status_row` is the line under a running turn while no row of it has the mark ([how](#the-moving-mark)), `turn_status` the one in a subagent's bar, `error_banner` an `Error` item.
- `tools.rs`: reads tool calls, without UI. Wording (`verbs`, and `own_wording` for calls that don't read by their kind: `kune_tool`, `codex_step`, `web_search`), `title`, `purpose` (what a command is for, in the agent's words), `program` (a command in a word or two, for a run's row), `doing` (what a running item does, for a subagent's bar), `detail` (what an MCP call was about, from its input by `TELLING`), `invocation`, `copy_text`, diffs (`edits`, `diff`, `change`), parsers for the Kune tools' answers (`waited`, `listed_threads`, `read_thread`…) and for Claude Code's web searches (`web_answer`), `is_denied`, `failure`, `duration`.
- `output.rs`: reads what calls gave back, without UI. `digest` cuts a command's output to what matters, `found_files` groups a search's by file and `matches` finds its pattern in a line, `read_lines` gets the code out of a read.
- `mcp.rs`: an MCP call in plain words (`mcp_call`) and an answer that's a list (`listed_things`).
- `motion.rs`: folds opening and closing (`Motion`, `Heights`, `reveal`). `arrival.rs`: new rows coming in, and the shelf's card changing what it shows (`Arrivals`, `rise`).
- `trail.rs`: the running turn's mark, resting on rows and moving between them (`Trail`, [how](#the-moving-mark)).
- `changes.rs`: the line under a turn that changed files, the files it opens onto and their diffs (`Changes`, `render`). `file_diff`, a changed file's diff or why there's none, is also [`git_history`](git_history.md)'s.
- `diagrams.rs`: mermaid diagrams in messages, drawn in the background by [`mermaid`](mermaid.md) (`load`, `diagram`).
- `subagent_bar.rs`: what a subagent's view has in place of the composer.

Composer:

- `composer.rs`: the box. `Shape` morphs between one row and two; `send_button`, `attach_button`, `mic_button` with its `waveform`, and the `measure_*` helpers.
- `dictation.rs`: `Dictation`, what's said on its way into the composer ([how](#dictating)).
- `composer_menu.rs`: `ComposerMenu`, the list for `@`, `/` and `$`.
- `placeholder.rs`: the composer's placeholder lines by `Moment` (new chat, reply, stopped, and one per `FollowUp`). A line with a sigil in it is a tip, shown only if `opens_menu` says its menu opens.
- `commands.rs`: the slash commands per harness (`SlashCommand`, `commands`, `leading`, `leading_for`), and `clears_goal`.
- `attachments.rs`: `Pending` files, `Thumbnails`, and how files and images draw, in the composer (`composer_strip`) and in messages (`message_attachments`). Both draw files as a `file_chip`; images are an `image_tile`, or in the thread a `shown_image`. `page_cards` draws `Block::Pages`, the pages the agent made in a row ([`html_page`](html_page.md)).
- `access.rs`: the access trigger. `context.rs`: the context meter, a ring with its percentage if `show_context_percentage` is on. `updates.rs`: checking for and offering harness updates on the start screen.
- `background.rs`: the shelf's line for what runs in the background (`running`, `item`), and whether it has a list to open (`opens`).
- `goal.rs`: the shelf's line for the goal (`item`, `Pursuit`), and how its checks draw in the timeline (`marker`).
- `usage_notice.rs`: when the shelf says a limit is nearly used up (`limit`), and dismissing it (`dismiss`).
- `approval.rs`: what an approval's card asks (`Ask`): "Run this command?" with the command under it, from the tool call it's for. `questions.rs`, `secret.rs`: the cards with a form (`QuestionForm`, `SecretForm`). `action.rs`: the details and warning on a card an agent asked for with `request_approval` (`facts`, `warning`), and `panel`, the box around what any approval is about.
- `row_action.rs`: the icon buttons of the shelf's lines and of messages that wait.
- `secret_scan.rs`: `scan` finds keys and passwords in a pasted text. `secret_paste.rs`: the dialog that offers to save them (`SecretPaste`).

Shared with other crates:

- `code_files.rs`: `CodeFiles`, which inline code in the agent's messages names a file that's there ([how](#inline-code-becomes-a-link)).
- `drafts.rs`: `Drafts`, every unsent message, saved to `paths::drafts_file`. Also used by [`workspace`](workspace.md) and [`sidebar`](sidebar.md).
- `title.rs`: title prompts and cleaning up what the model answers. `generate_title` (in `thread_view.rs`) is the sidebar's "Generate new title". `titling.rs`: `Titling`, the threads waiting for a generated title.
- `clock` in `timeline.rs`: a time of day, with the date if it isn't today.
- `status.rs`: `ThreadStatusIcon`, for tabs, the sidebar and the command palette.

## Inside `thread_view.rs`

In file order, roughly:

- **Types:** `ThreadTarget`, `ThreadViewEvent`, `Draft`, `Opened`, `Attempt` (a message on its way), `Echo` (how the timeline shows it), `Queued`, `Outgoing` (what a send takes out of the composer), `Mode`, `ChatLayout`.
- **Making a view:** `new`, `subagent`, `draft`, `open_draft`, then `build`, which wires the composer, menu and settings; `observe_host`; `open` subscribes to the thread's store.
- **A draft's choices:** `move_draft`, `continue_from`, `drop_source`, `toggle_worktree`, `pick_base`, `draft_worktree`, `set_client` (another host), `project_picker`; further down `draft_harness`, `default_base`.
- **What it shows:** `target`, `store`, `items`, `active_turn`, `working`, `files`; `source` and `source_thread` (what it continues); for subagents `subagent_call`, `shown_subagent`, `subagent_title`, `subagent_status`.
- **Store to rows:** `on_store_event`, `mark_dirty`, `sync_blocks`; `move_mark`, `asking`, `mark_asks` for the mark.
- **Folds and diffs:** `fold_work`, `move_fold`, `toggle`, `settle`, `shows`, `make_diffs`, `show_whole_diff`, `worked_motion`.
- **Status, hover, copy:** `update_turn_status`, `hover_row`, `message_key`, `mark_copied`.
- **State checks:** `turn_running`, `agent_working`, `follows_up`, `has_draft`, `can_send`; further down `loading` and `starting`, whether the start screen shows.
- **Suggested prompt and placeholder:** `suggestion`, `take_suggestion`, `dismiss_suggestion`, `moment`, `sync_placeholder`.
- **Sending:** `take_outgoing`, `send`, `try_send`, `show_echo`, `sync_echo`, `drop_echo`, `become_thread`, `send_unseen`, `sent`, `failed`, `restore`, `confirm_sent`, `retry`, `take_back`; `continue_elsewhere`; `prepare` starts the agent early.
- **Queue:** `enqueue`, `drain_queue`, `stop_and_send`, `remove_message`, `withdraw_steered`, `steer_queued`, `remove_queued`; their rows in the timeline: `arriving`, `waiting_messages`, `shows_waiting`, `waiting_look`.
- **Background work:** `background_item`, `toggle_background`, `stop_background`.
- **The goal:** `goal_row`, `toggle_goal`, `clear_goal`.
- **Idle compaction:** `cache_expiry`, `compaction_offer`, `compaction_item`, `compact`.
- **Attachments:** `pick_files`, `paste`, `drop_files`, `attach_paths`, `attach_image`, `add_pending`, `upload`, `attachment_failed`, `remove_attachment`.
- **Images and links in rows:** `load_thumbnails`, `load_diagrams`, `diagram_drawn`, `load_link_previews`, `load_code_files` (in `code_files.rs`), `view_image`, `view_diagram`, `open_viewer`, `viewer`.
- **Stopping:** `interrupt`, `stop_turn`, `unanswered`, `sync_taken_back`, `put_back`, `interrupt_turn`, `stop_session`.
- **Saved drafts:** `draft_key`, `keep_draft`, `drop_draft`, `clear_draft`, `write_draft`, `load_draft`, `load_previews`.
- **Approvals:** `answer`, `keep_secret`, `submit_secret`, `send_answer`, `sync_children`, `shown_approval`, `answer_shown`, the question steps (`pick_option`, `next_question`…), `approval_card`, `ask`, `apps_item`.
- **Menu and config:** `open_menu`, `opens_menu`, `harness_id`, `slash_commands`, `list_skills`; `harness_config`, `access_trigger`, `cycle_access`, `model_picker`, `pick_model`, `set_config`, `configure`.
- **Rendering:** `row_text`, `markdown_text`, `render_row`, `header`, `timeline`, `skeleton` (while a thread loads), `start_screen`, `recent_threads` (under a new thread's composer), `connection_banner`, `notice` (a line about something wrong, by the composer), `drop_hint`, `composer_card`, `shelf`, `shelf_rows`, `source_row`, `source_item`, `usage_row`, `usage_item`, `composer_footer`, `composer_box`, `render`.
- **Free functions:** `file_pill`, `auto_title`, `generate_title`, `text_generation_model`.

## How it works

### A store event becomes rows

1. `ThreadStore` ([`client`](client.md)) emits a `ThreadStoreEvent`. `on_store_event` only notes what's dirty: `Reset` clears the parsed markdown and diffs; inserts and changes call `mark_dirty` and start arrivals. A subagent's view listens to that subagent's `SubagentChange`s instead.
2. The store's observer in `open` sets `blocks_stale`. `render` then calls `sync_blocks` once, however many deltas came since the last frame. Folds, settings and `become_thread` call it directly.
3. `sync_blocks` runs `blocks::blocks`, then `blocks::splice` against the old ones, then splices the GPUI `ListState` and moves the selection along (`TextSelection::remap_rows`).
4. The list asks `render_row` for the rows in view. It loads images, diagrams and previews, makes open diffs, feeds the item's `Markdown`, and calls `timeline::render_block`. Spacing, hover and the arrival motion are added around that.

`row_text` gives what a row copies when it isn't drawn, with the same offsets.

### The moving mark

A running turn has one mark, and the row that has it says what's happening. It rests on the rows whose calls run, or between calls on the status row (`Block::Status`), which only says "Thinking" or "Working" and never repeats a row.

1. `sync_blocks` calls `move_mark`, which finds the turn's rows with something in progress (`Stop::Row`, by the row's first item), drops `Block::Status` if there are any, and tells the trail with `Trail::go`. A call that ended keeps the mark for `HOLD`, or the status row would blink between quick calls.
2. `go` compares that with where the mark is. The next call's row takes the status row's place, words and all (`rename`). Otherwise the mark goes there as a line (`run`), a second call's splits off (`split`), one that ends beside another goes back into it (`join`), and at the end of the turn it runs off from the answer's footer, which is where the status row was (`run_off`, `Stop::Footer`). On a call's row it just goes, as the row folds away.
3. A resting mark is drawn by its row (`mark_glyph`), in place of its icon, so it scrolls and clips with it. What the trail does to a row besides (icon, height, words) is its `Spot`. A `Flight` is drawn over the timeline by `Trail::overlay`.
4. `mark_asks` breaks the mark in two on the row that waits for an approval. If what's asked is about none of the rows, the status row is there for it.

A flight has a position for each end: `n` is the start of its node `n`'s mark, `n + 0.5` the end, and from there it's on its way to the next.

When the turn ends, `fold_work` closes its work with the motion of a fold that's clicked.

A subagent's view has no trail: its bar has the mark, and names the step (`tools::doing`).

### What a turn changed

`ThreadStore::changes` has the counts of every finished turn that changed files, and `blocks` puts a `Block::Changes` with them between the answer and its footer. Only a click loads more: `toggle_changes` the files (`Client::turn_changes`), `toggle_changed_file` one's text before and after (`Client::read_turn_file`). A turn's changes never change, so both are kept until the view closes; a failure is asked again on the next click. Where they come from is the [host's](host.md#a-checkpoint).

### Sending

1. Enter calls `send`. `take_outgoing` empties the composer into an `Outgoing`, whose `content` is the message's `ContentBlock`s and whose `from_content` reads them back.
2. While the agent works (`follows_up`), `settings.follow_up` decides. Queue adds it to the queue. Steer sends it into the turn, unless it's a command or others already wait. Interrupt puts it first and stops the turn.
3. Otherwise it becomes an `Attempt` with its thread and message IDs. From a draft, `try_send` first calls `Client::create_thread` (with `WorktreeOptions` for a worktree); `become_thread` turns the view into the thread and emits `ThreadViewEvent::Created`; then `try_send` runs again for `Client::send_message`.
4. The message shows at once: the host only has an item for it after starting the agent and taking a [checkpoint](host.md#a-checkpoint). `try_send` keeps it in `echo` (`show_echo`), and `sync_blocks` puts `Block::Echo` after the items, which it isn't one of, with "Starting" or "Working" under it. A new thread leaves the start screen with it, and has `Block::Worktree` under it if it gets one. `sync_echo` drops it once the thread's own item, with the same ID, is there; `failed`, `take_back` and `put_back` drop it too. A steered message has none: it shows as one that waits (below). A tab closed meanwhile still sends (`send_unseen`).
5. `sent` starts the auto title and drains the queue. `failed` puts the message back (`restore`), or at the front of the queue, which then waits for the user (`queue_held`).

**A lost reply** (`ClientError::Disconnected` or `Timeout`): the message may have arrived, so it stays in `unconfirmed`, and in the timeline, and is never resent by itself. `confirm_sent` runs on every host or store change, looking for the thread, then the message. `unconfirmed_notice` offers Retry, with the same IDs so the host can tell it's the same one, or Edit, which takes it back.

**Queue:** `drain_queue` runs on every store, host and connection change, and sends one message once nothing runs or is on its way. `steering` holds steered messages until their items arrive; one from the queue is in it from the moment it's sent. A queued message keeps its ID wherever it goes (`Attempt::queued`, `Steering::id`), so its row stays the same one.

Both are the last rows of the timeline, as messages with a dashed border, or a solid one and a fill once steered (`Block::Waiting`), steered ones first. Each has an `Item` made for it when it's sent (`Outgoing::message`), as `user_message` draws items. They aren't the thread's, so `sync_blocks` adds them from `waiting_messages`, and `render` calls it when they aren't what the rows show (`shows_waiting`). What each can do is worked out when it's drawn (`waiting_look`), and its buttons show on hover, beside it. Sending one scrolls to the end.

Both have "Stop and send" (`stop_and_send`) and "Remove" (`remove_message`). The shortcuts `SteerQueued` and `StopAndSendQueued` act on the first one that can (`next_waiting`), and only its tooltips show the keys. Stopping puts a queued message first; a steered one the agent already has and goes on with by itself. Removing a steered one asks the host (`Client::withdraw_message`), and if the agent has read it by then, it shows in the timeline.

**Starting early:** while something is being written, `prepare` calls `Client::prepare_session`, as agents take seconds to come up. It repeats, since the host ends a session nothing comes for.

**Stopping:** `stop_turn` before the agent has answered takes the message back. `interrupt_turn` asks the host to withdraw the turn, and `sync_taken_back` waits until it's gone, then `put_back`s the text. Not with something written, queued or steered.

### Context handoffs

In a thread, the model picker lists every harness's models. `configure` calls `Client::set_thread_harness` for another harness's model, `set_thread_config` for one of the same. Either way the next message goes to the new model with what it missed; how it's told is the [host's](host.md#a-handoff). The timeline shows the `ItemKind::Handoff` that comes of it (`handoff_marker`), naming the models with their harness's mark (`handoff_models`).

The timeline's rows call this a context handoff and mark it with `IconName::Transfer`. The action that starts a new thread is "Continue in a new thread", with `IconName::Continue`.

The button under an answer (`continue_button`) emits `ThreadViewEvent::Continue`, and the [workspace](workspace.md) opens a draft and calls `continue_from`. The draft takes over the source's agent and folder (`Draft::from`, `files`), says on the shelf which thread it continues (`source_row`), and `try_send` calls `Client::fork_thread` for it. The thread has `Block::Source` as its first row, which opens the source and names the models once its first message has gone out. It keeps the source's title, so there's no auto title.

### The composer menu

The composer's triggers are set in `build`; `TextInputEvent::WordTriggered` calls `open_menu`, which hands `ComposerMenu` its source: the thread's files (`Client::search_files`) and its project's secrets, `slash_commands`, or `list_skills`. The search is what's typed after the sigil in the composer itself (`ComposerMenu::sync`, `TextInput::typed_since`). Picking emits `Picked`, and `build`'s subscription puts a pill in its place.

`@` has a tab each for files and secrets, and one for both (`TABS`). `show_mentions` puts `matches` together from `secrets`, which are there at once, and `found`, the last file search; `is_waiting` is only about the latter. With both in the list, headings are lines of it, so `line_of` maps an entry to its line. Descriptions start at the same place: `names` is how wide the widest name is, up to `NAMES`.

When sent, `Outgoing::content` makes an `@` pill a `ContentBlock::FileRef` (with `lines` for `@src/a.rs:40-52`, which `mention_path` puts in for the file viewer), or a `ContentBlock::Secret` if it has the `SECRET_ICON`, and a `$` pill a `ContentBlock::Skill`, which each harness writes its own way. A `/` pill stays text, which the harness runs.

`handle_keys` wraps the composer while the menu shows. `step` and `pick_selected` return false with nothing to pick, so the key goes on to the composer and enter sends. Keys pressed while the list loads apply once it's there (`arrived`).

### Attachments

Every way in ends in `add_pending` and `upload`, which sends the bytes to the thread's host. The exception is a file over `MAX_ATTACHMENT`: `attach_paths` puts its path in the message instead (`mention_path`). On another device's host, which can't read that path, it fails as too large. `can_send` waits until all are `PendingState::Ready`. Sent files draw from the host's copy (`ImageRef::Stored`), or from the composer's preview if they were sent from this view (`take_outgoing`). Images a message links to (`ImageRef::Linked`) are loaded per message.

`drop_hint` covers the composer while files are dragged over the view, but takes no input: the whole view is what they're dropped on.

### Dictating

[`voice`](voice.md) listens and gives text; `dictation.rs` puts it in the composer.

1. `press_mic` starts on the press, not the click, so no word is missed. `dictate` takes the selection as the place for the text.
2. Each `Heard::Text` is everything said so far, so `write_heard` replaces what it wrote before (`TextInput::revise`). If the text there isn't what it wrote (`Dictation::is_intact`), the user changed it, and dictating ends.
3. A click, escape (`FinishDictating`) or leaving the view calls `finish_dictating`, which turns the microphone off. The last words come a moment later, as `Heard::Done`. Enter does the same with `Then::Send`, and the message goes once they're there. Going to another app doesn't end it.

What's said always interrupts a running turn (`send_as(FollowUp::Interrupt)`), whatever `settings.follow_up` is, in voice mode and with Enter while dictating.

**Voice mode** is a dictation with `voice` set, which goes on and sends by itself. Holding the button turns it on (`Hold`, `start_voice_mode`); it dictates from the press as always, and what's said by then is kept.

- Each pause comes as `Heard::Said`, to `take_said`. If it can't go yet (`can_send`, `can_interrupt`), it stays in the composer and `send_said` tries on until it can, unless more is being said by then, which goes with it.
- `Said::Stop` stops the turn (`stop_when_said`), or the one about to start. Unlike the Stop button it also takes back messages the agent hasn't read, steered or waiting for the interrupted turn to end (`withdraw_unread`), as it would go on with those, and never puts the message back in the composer, where the next one would be added to it.
- `Dictation::place` is `None` between two messages, so what's typed then doesn't end it, and is sent with the next one.
- Enter sends what's said so far (`Listening::cut`). A click, escape or leaving the view ends it, and what's not sent stays.

The mic and send buttons always take the same room together, or the composer could change its shape: `takeover` is how far the mic has grown over send. In voice mode it gives that room back while the agent works, for Stop. Without a model the button is dimmed and opens the settings (`SetUpDictation`, handled by the [shell](app_shell.md)). There's none with `DeviceSettings::dictation` off, or without a `Voice` global, as in most tests.

### The composer's place

`render` makes one `composer_card` and gives it to `start_screen`, in the middle, or puts it under the timeline. It's in a [`Glide`](ui.md#motion), so it slides down when the first message shows, and back up when that failed or was taken back.

Where it was last drawn is in a `ComposerPlace` (`composer.rs`), which the [workspace](workspace.md) shares between its views, so it also slides on going from a new thread to a chat and back, in one tab or two. It moves only when it changes places (`ComposerPlace::go`), so resizing the window or going from chat to chat doesn't animate. On the way it passes over the timeline, or over the recent threads and updates under it on the start screen. Those stay hidden until it's nearly there and then fade in (`ComposerPlace::rest_opacity`). `clear` it when something without a composer shows, as a subagent's view does, or the next one slides in from an old place.

### The shelf

The strip above the composer. Each render, `shelf_rows` lists what's on it now, from the top down: `(ShelfKey, ShelfRow)`, a key and the data to draw it from. `shelf` syncs that into a [`Rows`](ui.md#motion), which keeps rows that are gone until they have slid out, and draws every row in it. Nothing animates until everything has loaded once (`shelf_ready`), so what's there on opening just shows.

An approval and the offer to compact share `ShelfKey::Card`: when one takes over from another, or a question from the one before, the row stays, its body moves to the new height and the content fades in (`Arrivals::card`). Background tasks have a `Rows` of their own in the open list.

What's there is either a [`ShelfLine`](ui.md), which says how something is in the timeline's type (a muted verb, a title, muted detail, notes at the end that its buttons replace on hover), or a `ShelfCard`, which asks something and has its buttons on its last line. Messages that wait aren't on the shelf but at the end of the timeline.

### Approvals, questions and secrets

`shown_approval` picks one at a time: the thread's own first, then those of threads its agent started. `sync_children` keeps those threads' stores open while they wait. `approval_card` draws it on the shelf as a plain card, a `QuestionForm`, a `SecretForm`, or `apps_item` if it's whether an agent may use the device's apps (`Approval::computer_use`).

A plain card asks in Kune's words (`Ask::new`) and shows what it's about under that, for the kinds of tool it knows: the harnesses' titles say it each in their own way. A title that says more than the tool call does (`says_more`, some of Codex's) is kept as the question. The call comes from the store of the thread that asks (`ask`, `ThreadStore::tool_call`), which may be a subagent's.

Answers go through `send_answer` with `Client::resolve_approval`, or `Client::provide_secret` for a secret. `answering` keeps the buttons off until the approval is gone (`prune_answering`). The allow actions do nothing for questions and secrets; only denying works on every kind. One with an `action` has its own button label. "Allow for session" is there only if `Approval::can_allow_for_session`; the harness's `reason` for asking, if any, is below the detail.

A `SecretForm` gives the value for the session, or with "Save to project" on (`keep_secret`) saves it to the project under the name beside it: `submit_secret` then calls `Client::save_secret` and `Client::provide_saved_secret`.

### Pasting a secret

`catch_secrets` captures the composer's `Paste` before the input gets it. If `scan` finds something, the paste is held back in `secret_paste` and `paste_dialog` asks. Saving calls `Client::save_secret` for each and inserts the text with mentions in their place (`SecretPaste::pieces`); "Paste as text" inserts it as it was. Closing it inserts nothing. `close_paste` wipes the values but keeps the rest, as the dialog is still fading out.

### Background work

`shelf_rows` puts one line on the shelf (`background_item`) while `ThreadStore::background` has anything. One task is that line, with its stop button. Several are named on it and it opens onto a list with a line each (`background::opens`, `background_open` per view). A task says what a subagent does now, or a described command's own text, and that it needs approval if its thread waits for one. A subagent has its harness's icon, and its row opens it (`open_subagent`). A command's output isn't shown: Claude Code only writes it to a file on the host. `update_turn_status` keeps the ticker going for the times while they show. A task that ends leaves the list, and its marker comes in the timeline.

### The goal

While `ThreadStore::goal` has one, `goal_row` puts it on top of the background work. Its `Pursuit` says whether the agent is at it, waits for something in the background that it goes on from by itself (not Codex), or stopped with the goal still set, which the next message goes on with. Open, the condition wraps instead of being cut, with why the last check failed below it. Setting a goal is an ordinary message; how it's pursued is the [host's](host.md#a-goal).

The row's button and `/goal clear` both call `Client::clear_goal`, which also stops the turn. `send` catches the command (`commands::clears_goal`) because as a follow-up it would wait for a turn that only ends with the goal.

### The usage notice

From `CLOSE` on, `usage_row` puts one line on the shelf for the thread's or draft's agent; it only informs. `usage_notice::limit` picks the most pressing of the limits that are close and not dismissed (`HarnessUsage::tightest_for`), so one that isn't close can't hide one that is. A limit for one model counts only when the thread is on that model. The ring and texts are [`usage`](usage.md)'s.

A dismissal is kept per host, harness and limit in the `Dismissed` global, so it holds in every thread until a restart. It ends when the limit reaches the next `Level` or a new window starts.

### Inline code becomes a link

1. `render_row` → `load_code_files` takes a message's `Markdown::inline_codes`. `CodePath::of` ([`client`](client.md)) drops what can't be a path; the rest is only a candidate, and looks like any code until the host answers.
2. `ask_for_code_files` → `Client::find_files` → `host/src/files.rs: find`: the file at that path, or the only one in the project whose path ends in it. Missing, a folder or more than one: no link.
3. `code_files_found` keeps the answers in `known`; `assistant_message` gives them to `markdown` as `Embeds.files`, and a click is `open_code_file` → `ThreadViewEvent::OpenFile`.
4. `recheck_code_files` raises `round` when a tool call that may change files ends, so what's drawn is asked about again. The old answer shows until the new one is there, or links would flicker.

### Titles

After a new thread's first message, `auto_title` asks the text generation model (`text_generation_model`) and falls back to the message's first line (`title_from_message`). It only renames a thread still called `DEFAULT_THREAD_TITLE`, so a name given by hand stays, and it isn't tied to the view, so closing the tab doesn't lose it. A worktree's branch starts with the first line's name, so the agent needn't wait, and is renamed after the generated title (`Client::rename_worktree_branch`), even with `settings.generate_titles` off. A message that's just a command uses `SlashCommand::title`.

While a title is generated, here or by `generate_title`, its thread is in the global `Titling`, which the [sidebar](sidebar.md) shows.

### Saved drafts

`keep_draft` writes what the composer holds to `Drafts` under `draft_key`: `DraftKey::New` for a new thread, with what it starts with (`Start`), or `DraftKey::Thread`. `new` and `open_draft` read it back with `load_draft`; the workspace calls it too when a discarded draft is restored. `Drafts` notifies only when its list changes, not on every key, and saves after a pause and on quit.

## Changing things

- **A Kune MCP tool's row:** its words in `tools::kune_tool`. Those that use apps have the agent's pointer as icon (`uses_apps`); `use_window` reads by the steps that were done (`use_verbs`, `steps_note`). To draw its answer, add a parser there and a body in `timeline::tool_body`. If it can open without any output or input, `has_body` must agree. The tool itself is in [`mcp`](mcp.md) (`tools.rs`) and `crates/host/src/mcp_backend.rs`.
- **How an MCP tool reads:** by the rules in `mcp::mcp_call`, from a verb in its name (`VERBS`) and the words beside it. One that doesn't read well that way gets a line in `OWN`. A server with a mark of its own goes in `call_icon`, and then isn't named on the row (`is_github` in `tool_row`).
- **What counts as a pass or a failure in a command's output:** `is_pass` and `starts_failure` in `output.rs`, and `tools::tone` for the colors.
- **Another kind of tool call:** `ToolKind` in [`protocol`](protocol.md), set by the host's harness parsers. Here: `verbs`, `title`, `invocation` and `copy_text` in `tools.rs`, `tool_icon`, `tool_row` and `tool_body` in `timeline.rs`, `run_kind` in `blocks.rs`. An icon for one `ToolKind::Other` tool, by name, goes in `call_icon`.
- **Another item kind:** `ItemKind` in `protocol`, then `render_block`, `is_line`, and `row_text` if it has text to copy.
- **Another kind of row:** `Block`, `Block::items` and `blocks` in `blocks.rs`; `render_block` and `is_line` in `timeline.rs`; spacing in `render_row`. If hovering it should show a message's actions, `message_key`.
- **A slash command:** the harness's list in `commands.rs`. The harness runs it as text, so it must already know it.
- **Another sigil:** a trigger in `build`, `open_menu`, then `Kind` and `Entry` in `composer_menu.rs`, and `message_pills` to draw it in sent messages.
- **A control in the composer:** beside the send button, in `composer_box` inside the measured controls (`Shape::measure_controls`), or the one-row layout gets its room wrong. Below the box, `composer_footer`. Above it, a `ShelfKey` and a `ShelfRow` in `shelf_rows`, drawn in `shelf`.
- **A setting that changes rows' heights:** add it to `ChatLayout`, which re-derives and remeasures them; then pass it to `blocks` or `Timeline`. The setting itself is in [`settings`](settings.md) and [`settings_ui`](settings_ui.md).
- **Anything that changes what the composer holds or a draft starts with:** call `keep_draft` after. If the agent would start differently, also `prepare`.
- **What a draft saves:** `Start` and `SavedNew` in `drafts.rs`, `keep_draft`, `open_draft`. New fields need a serde default, or an old file fails to parse and is set aside with every draft in it.
- **A shortcut:** an action in `lib.rs`, registered in `init` ([`keymap`](keymap.md)), and an `on_action` in `render`.

## Gotchas

Timeline:

- A delta must re-measure only a row or two. Whatever changes a row's height without changing its block has to call `mark_dirty` or remeasure the list, or the old height stays.
- `blocks::splice` also redraws a changed block's neighbours, since spacing depends on them.
- A row's agent comes from its item's session, since a thread can change agent: `Timeline::harness` isn't always the thread's.
- `Block::Changes` has no item, so its folds (`Fold::Changes`, `Fold::File`) remeasure its row (`remeasure_changes`) instead of `mark_dirty`. All its files are one row, which is why it shows only some at first.
- `Block::Source` is added by `sync_blocks` too. The `Handoff` item a continued thread starts with is hidden, as it says the same.
- `Block::Waiting` has no item of the thread's either: its fold remeasures its row (`mark_fold_dirty`), found by the ID of the item made for it.
- `Block::Worktree` stays under the first message. It isn't an item: `sync_blocks` adds it when the thread has a worktree of its own (`worktree_branch`), so one shared with the thread that started it, or the one it continues, shows none.
- A `BackgroundEnded` item (`background_marker`) that came while the answer was written goes under the turn's footer, or the answer would lose it. One in the middle of the work folds with it. So it is with a goal's verdict (`GoalChecked`, `blocks::goes_under`).
- Folded work keeps in view what `stays_in_view` names: steered messages, shown images, subagents at work.
- Rows say where their glyphs are when they're drawn (`Trail::placed`), so `overlay` goes after the list, and a flight only knows a new row a frame later. One whose rows aren't drawn, or are too far apart, isn't flown: the mark is just there. Nothing may stay in the overlay without a row to follow: the work folds when a turn ends, and it would be on top of the answer.
- Calls fold into a row with others while they have the mark, which changes the row's first item: `Trail::follow` renames the stop.
- A row the trail brings (`Trail::brings`) fades in its words only, not its glyph, so `render_row` leaves out `rise`.
- A row that's live only because it's a run with the mark on it stays live between two of its calls (`run`).
- A row animates only if its item arrived live. Ones from a snapshot or a replay after reconnecting just show. Nothing moves with reduce motion.
- One `TextSelection` covers the whole timeline. Controls over it need `keep_press`, or pressing them starts a selection.
- A tool body draws no box of its own: `tool_call` puts it in one, and a diff in it is `frameless`.
- A row's notes and buttons come right after its text, so only the text gives way when there's no room.
- GPUI only applies `group_drag_over` to something with a hitbox, so `drop_hint` has a `group` it doesn't otherwise need.
- A web search shows icons from its sites' own pages (`WebPage::home`), so a site isn't told which of its pages came up. A closed row asks only the few sites it shows (`shown_sites`).
- Link previews that arrive while text is selected wait in `arrived_previews`, since titles change the offsets.
- Tool calls have Claude Code's input shapes; the host converts Codex's and Grok's.
- `KUNE_TOOLS` must match the `mcp` crate's `NAME`, and `DENIALS` the texts the host and Claude Code answer a refusal with.
- A linked image has no copy kept, as an agent may redraw the same file. That's why they're loaded per message.
- Diagrams are kept by their source and dropped when the theme changes, since its colors are in them.
- An old message may have its file mentions as plain `@path` text; `message_pills` still finds them.

Sending and drafts:

- The view keeps the `Client` it was made with and sends everything through it, whatever tab is active when a reply comes. Only moving a draft changes it.
- A draft has no project while there are none (`lacks_project`, `ThreadTarget::NoProject`). It can't be sent, isn't kept in `Drafts` and starts no agent until `move_draft` gives it one. `composer::add_project` stands in for the project picker; its `AddFirstProject` action is [`app_shell`](app_shell.md)'s to handle.
- A draft doesn't exist on its host until the first message. `send` gives the draft a new thread ID each time, since without a reply the old one may exist.
- The queue lives in the view: closing the tab drops it. A message on its way or queued isn't a saved draft.
- Drafts of threads and projects that are gone stay in the file: a hidden project can come back.
- Attachments live on the host they went to, so moving a draft to another one uploads them again, read back from the old host if the draft came from disk.
- Worktrees by default don't apply to a folder without a commit (`draft_worktree`): the thread runs in the folder itself.
- `prepare` skips a draft that gets a worktree, which isn't there yet. Opening a thread doesn't start its agent either.
- Nor does it start one for a draft that will copy another thread's conversation (the same model, in the same folder), since an agent started without it would be thrown away.
- A draft that continues a thread is kept in `Drafts` even with nothing written, or reopening its tab would lose what it continues. `Drafts::summary` leaves it out of lists until something is.
- Moving a draft to another project drops what it continues.
- A picked model, effort or access becomes the default for new drafts, and so does a harness picked in a draft, but not one picked in a thread. `draft_harness` stands in for one that isn't installed or is turned off.
- Pasted bitmaps become PNG: models don't take BMP.
- A host never checks its harnesses for updates by itself. Drafts ask it to, at most every `CHECK_EVERY`, as a check runs every CLI.

Composer:

- `Shape` works out the new layout's height rather than measuring it, as it isn't laid out yet on the frame the change starts. Changes to the box's padding or rows must be made in `Shape::look` too.
- A `ShelfRow` holds all that drawing it needs, because a row that leaves is drawn after what it showed is gone. Background work and approvals are the exceptions, kept in `background_tasks` and `last_approval` until their row is gone.
- The menu draws over the timeline and raises the rest of the shelf, so opening it moves nothing. It hides while an approval waits.
- `CycleAccess` and `AcceptSuggestion` bind in `ThreadView > TextInput`, as deep as the input's own `shift-tab` and `tab`, so they win. [`app_shell`](app_shell.md) sends `CycleAccess` to the active thread when the focus is elsewhere.
- The offer to compact an idle thread is the app's (`IdleCompact::OnReturn`), on any host. Compacting before the cache expires is up to the host.

Approvals:

- Those of threads the agent started show here too: otherwise a `wait_thread` would hang on a tab nobody is looking at.
- A subagent's are answered on its thread, not in its own view.
- A secret never goes through `resolve_approval`, which can only decline it.

Pasted secrets:

- `scan` would rather miss one than ask about something harmless, since the dialog is in the way of every paste it's wrong about. Known prefixes need a long run of letters and digits after them, and values set by name have to look random. Add a service to `PREFIXES`, the longer prefix first.
- Test keys in `secret_scan.rs` are put together from parts, so secret scanners leave the repo alone.
- A key that was held back never reaches the composer, so it isn't in its undo history or in a saved draft.

- Inline code is never a link by its looks: `CodePath` only decides what to ask about. An `exact` path (absolute, or from `./`) must not lead to another file that ends the same.
- An older host answers `FindFiles` with `Unsupported`; its chats show no such links.

## Tests

- Unit tests are in the modules. `blocks.rs` and `tools.rs` have the most; `trail.rs` steps a trail over made-up rows (`Rows`); `composer_menu.rs` tests the menu in a window of its own (`Bench`).
- `tests/thread_view.rs` drives a real view over an in-process host with `FakeHarness` ([`host`](host.md)). `setup` starts it, `setup_with` and `lossy_thread` can lose a request or reply, `busy_thread` and `running_thread` leave a turn running, and `wait_for_bounds` finds an element by its `debug_selector`.
- `cargo test -p thread_view`. Tests that look for elements need a debug build.
- Moving drafts across hosts and tabs is tested in `crates/workspace/tests/hosts.rs`.
