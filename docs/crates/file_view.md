# file_view

A file of a project or worktree: text to read and edit, a Markdown file's preview, or a picture. `FileView` is a tab in the right sidebar of [`app_shell`](app_shell.md). It reads and writes through [`client`](client.md), so files on another device work the same way.

The text engine is `gpui-base`'s `EditorState` and its `Editor` element: a rope, a virtual list of lines, selection, editing, undo and search. Colors, highlighting, the search bar and everything about saving are ours.

## Map

- `src/lib.rs`: `init`: the engine's setup (`init_editor`, and `init_languages` for which brackets and quotes close themselves), and the commands in the `FileView` context: `Save`, `Find`, `Replace`, `AddToChat`, `TogglePreview` and so on.
- `src/view.rs`: `FileView`: `load` and `loaded`, `set_text`, `go_to_line`, the search (`find`, `search_changed`, `go_to_match`, `reveal`, `replace_match`, `replace_matches`), `add_to_chat` with `selected_lines`, `toggle_preview`, the right-click `menu`, the `header`, and what's shown (`Content`). `failure` and `not_text` have the messages.
- `src/edit.rs`: what editing adds to `FileView`: `edited`, `save` and `written`, `disk_changed`, `keep_mine` and `take_theirs`, and the `trouble_bar`. `OnDisk` is the file as it was last read or written, `Trouble` why it can't be saved.
- `src/unsaved.rs`: `Unsaved`, the global with every file's unsaved text, saved to `paths::unsaved_file`. A `FileKey` is a file on a device.
- `src/endings.rs`: `to_lf`, and `restore`, which gives a text the line endings of the file on disk.
- `src/indent.rs`: `of`, what Tab types in a file.
- `src/preview.rs`: `Preview`, a Markdown file as a list with a `Row` for each block: `parsed`, `render_row`, `load_picture`, `draw_diagram`, `open_link`.
- `src/gutter.rs`: `Marks`, the lines that differ from the last commit: `read`, `compare`, `mark`, the clickable `strips`, and `peek` with its popover.
- `src/scrollbar.rs`: `renderer`, which puts [`ui`](ui.md)'s `Scrollbar`s in place of the engine's.
- `src/change.rs`: `changes`, the lines that differ between two texts, `moved`, where an offset went, and `merge`, two sides' changes to the same text.
- `src/highlighter.rs`: `SyntaxHighlighter`, the engine's `InputHighlighter` on top of [`markdown`](markdown.md)'s `LineHighlighter`. `ThemeStyles` gives its tokens their colors.

## How it works

**Loading.** `load` → `Client::read_file` → `loaded`. If there's no text and the name is an image's, it asks `Client::linked_image`. The way from a click to here is [Opening a file](../architecture.md#opening-a-file).

**Opening it elsewhere.** The header's button hands `local_path` to the system. It's only there for files on this device (`HostStore::folder` has the root), and also for those that can't be shown here.

**Adding to the chat.** `add_to_chat` emits `FileViewEvent::AddToChat` with the selected lines, or none for the whole file. What happens then is [Adding a file to the chat](../architecture.md#adding-a-file-to-the-chat).

**Editing.** `edited` runs after every change to the text or to `on_disk`. It compares the two (undoing back to what's saved is no change), and puts the text in `Unsaved` or takes it out. The tab's dot, the question before closing and the text after a restart all come from there: a new view starts with what's in it (`restore_unsaved`).

**Saving.** `save` sends the text with the version it was read with, and ends in `FileViewEvent::Saved` or `SaveFailed`. If the host wrote nothing, as the file is another by now, it's loaded and then saved again (`save_once_loaded`). Adding to the chat saves too, as the agent reads the file from the disk.

**Someone else's change.** Agents write the same files, so `disk_changed` merges what's new into the unsaved text by lines. Changes on the same or neighboring lines are a `Trouble::Clash`: the text stays as it is, and the bar offers "Keep mine" (mine where they clash, theirs elsewhere) and "Use theirs", which can be undone.

**Following the disk.** The view holds a `FileWatch`. A `FilesChanged` with the file, a folder it's in, or `rescan` loads it again. `set_text` replaces only the lines that differ, so the selection, the place in the file and the colors stay. A change during a load or a save sets `stale`, which loads once more after it.

**Preview.** A Markdown file has a `Preview` next to its editor, and `previewing` says which one shows. It starts with the preview, unless it's opened at a line. `shown_preview` is what the rest of `FileView` asks.

- The preview gets edits once it shows (`preview_behind`). `Preview::set_text` parses it in the background with `parse_document` ([`markdown`](markdown.md)), and `parsed` replaces only the rows whose blocks changed.
- Every row knows its lines in the source. Switching goes to the same part (`show_line`, `top_line`), and Add to Chat sends the whole lines of the selected blocks.
- Finding is the engine's, so `find` goes to the source, with what was selected.
- `open_link`: `#…` goes to a heading, and a file's address becomes `FileViewEvent::Open`. Links and pictures start at the file's folder, or at the root with a `/` (`FilePlace::of_document_link` in [`client`](client.md)).
- Pictures and diagrams load once their row is drawn. A picture loads again when its file changes; diagrams are drawn again in a new theme's colors.

**Changes since the last commit.** `Marks` is a view over the editor.

- `read` gets the committed text (`Client::read_committed`) at first and again when the `GitWatch` says HEAD moved. `FileView` calls `text_changed` after each edit and load. Either one runs `compare` in the background.
- `mark` gives the engine a bar in the gutter for each change, which it moves along with edits until the next `compare`. `scroll_marks` has them for the scrollbar.
- A click on a change with old lines opens `peek`: the old ones over the new ones, as a [`diff`](diff.md). Lines that are only new have nothing to show.
- There are no marks for a file that isn't in the last commit, nor from a host that doesn't know the command.

**Highlighting.** `Rows` keeps each row's tokens and the state the parser ended it in. An edit marks what has to be read again; `push` stops as soon as a row ends in the same state as before. `update` reads the first rows right away (`parse_now`, which has a time limit) and leaves the rest to the background (`parse_rest`).

**Search.** The engine finds and paints the matches. `reveal` scrolls sideways to one a frame later, as the engine does that only for rows it has laid out.

## Changing things

- **A shortcut**: an action and its command in `lib.rs`, `.on_action` in `FileView::render`.
- **An engine shortcut Kune needs for itself**: `DROPPED`.
- **Another kind of file**: a `Content` variant, filled in `load`, drawn in `body`.
- **Which language a file is in**: `language` gives its extension or name to `find_syntax` in `markdown`.
- **What a Markdown block looks like**: `Renderer` in [`markdown`](markdown.md), which chats use too.
- **What Tab types in a new file, or which quotes close themselves**: `usual` in `indent.rs`, `init_languages` in `lib.rs`.

## Gotchas

- `gpui_base::init` binds keys for all of its components, in contexts Kune has too (`Popover`). `init_editor` keeps only the editor's, whose context is `Input`. Going by the actions' names would lose some: selecting with the arrows is `ui::SelectLeft` and so on. Nothing else may call `gpui_base::init`.
- `text_bounds` moves with the scroll. The part in view is `input_bounds`, less `text_origin_offset` for the line numbers.
- The editor's text has only `\n`, except for what's pasted on Windows. Read it with `FileView::text`, never compare it with the file as it is on disk.
- A file is read-only when its host gives no version: it's write-protected, not all of it is valid text, or the host is from before 0.49.
- `set_value` forgets the scroll position, the selection and what can be undone, and highlights everything again. It's only for the first text. `set_readonly(true)` forgets the undo steps too.
- A load that started before a save may have the old text, so `save` drops it and `load` waits for the save.
- The engine's `replace_all_search_matches` goes to the top of the file, so `replace_matches` uses `set_text`.
- The engine paints the selection and matches only while the window is active, so screenshots of one in the background lack them.
- The engine shows the selection only while it has the focus. `menu` lends it the menu's (`set_selection_focus`), or the lines would lose their highlight as it opens.
- The engine applies a scroll while it's laid out, and nothing renders again after that. So `Marks::render` makes its strips in a `canvas`, after the editor.
- The engine's `EditorScrollbarContext` leaves out the line numbers and counts its margin on the right twice. `scrollbar.rs` makes up for both, or the wheel would jump over the numbers and the thumb stop short of the end.
- The committed file is read from the repository its folder is in, but only the root's HEAD is watched: a commit in a repository inside the project shows once the file is opened again.
- `FileView::loaded`, `FileView::written` and `Preview::parsed` drop the task they run in, so nothing after that can wait.
- Lines over `MAX_LINE` aren't highlighted: a minified file would hold a thread for seconds.
- With no connection, what's shown stays. A reconnect sends `rescan`.

- Pictures on the web are never loaded, as in chats ([why](markdown.md#gotchas)).

## Tests

`cargo test -p file_view`: `src/tests.rs` opens and edits files of a real `Host` and changes them on disk, some in a git repository; `change.rs` merges random edits; `highlighter.rs` compares random edits with highlighting from scratch.
