# file_view

A file of a project or worktree, read-only: text with highlighting and search, or a picture. `FileView` is a tab in the right sidebar of [`app_shell`](app_shell.md). It reads through [`client`](client.md), so files on another device open the same way.

The text engine is `gpui-base`'s `EditorState` and its `Editor` element: a rope, a virtual list of lines, selection, search, and editing, which `set_readonly` turns off. Colors, highlighting and the search bar are ours.

## Map

- `src/lib.rs`: `init`: the engine's setup (`init_editor`, `style_scrollbars`), and the `AddToChat`, `Find`, `FindNext` and `FindPrevious` commands in the `FileView` context.
- `src/view.rs`: `FileView`: `load` and `loaded`, `set_text`, `go_to_line`, the search (`find`, `search_changed`, `go_to_match`, `reveal`), `add_to_chat` with `selected_lines`, the right-click `menu`, the `header`, and what's shown (`Content`). `failure` and `not_text` have the messages.
- `src/change.rs`: `changes`, the lines that differ between two texts, and `moved`, where an offset went.
- `src/highlighter.rs`: `SyntaxHighlighter`, the engine's `InputHighlighter` on top of [`markdown`](markdown.md)'s `LineHighlighter`. `ThemeStyles` gives its tokens their colors.

## How it works

**Loading.** `load` → `Client::read_file` → `loaded`. If there's no text and the name is an image's, it asks `Client::linked_image`. The way from a click to here is [Opening a file](../architecture.md#opening-a-file).

**Opening it elsewhere.** The header's button hands `local_path` to the system. It's only there for files on this device (`HostStore::folder` has the root), and also for those that can't be shown here.

**Adding to the chat.** `add_to_chat` emits `FileViewEvent::AddToChat` with the selected lines, or none for the whole file. What happens then is [Adding a file to the chat](../architecture.md#adding-a-file-to-the-chat).

**Following the disk.** The view holds a `FileWatch`. A `FilesChanged` with the file, a folder it's in, or `rescan` loads it again. `set_text` replaces only the lines that differ, so the selection, the place in the file and the colors stay. A change during a load sets `stale`, which loads once more after it.

**Highlighting.** `Rows` keeps each row's tokens and the state the parser ended it in. An edit marks what has to be read again; `push` stops as soon as a row ends in the same state as before. `update` reads the first rows right away (`parse_now`, which has a time limit) and leaves the rest to the background (`parse_rest`).

**Search.** The engine finds and paints the matches. `reveal` scrolls sideways to one a frame later, as the engine does that only for rows it has laid out.

## Changing things

- **A shortcut**: an action and its command in `lib.rs`, `.on_action` in `FileView::render`.
- **An engine shortcut Kune needs for itself**: `DROPPED`.
- **Another kind of file**: a `Content` variant, filled in `load`, drawn in `body`.
- **Which language a file is in**: `language` gives its extension or name to `find_syntax` in `markdown`.
- **Editing**: the engine can already. Missing are a host command that writes without undoing someone else's change, what `loaded` does with unsaved text, and CRLF: `loaded` turns it into LF, and the engine types LF.

## Gotchas

- `gpui_base::init` binds keys for all of its components, in contexts Kune has too (`Popover`). `init_editor` keeps only the editor's, whose context is `Input`. Going by the actions' names would lose some: selecting with the arrows is `ui::SelectLeft` and so on. Nothing else may call `gpui_base::init`.
- `text_bounds` moves with the scroll. The part in view is `input_bounds`, less `text_origin_offset` for the line numbers.
- `set_value` forgets the scroll position and the selection, and highlights everything again. It's only for the first text.
- The engine paints the selection and matches only while the window is active, so screenshots of one in the background lack them.
- The engine shows the selection only while it has the focus. `menu` lends it the menu's (`set_selection_focus`), or the lines would lose their highlight as it opens.
- `loaded` drops the task it runs in, so that has to come last.
- Lines over `MAX_LINE` aren't highlighted: a minified file would hold a thread for seconds.
- With no connection, what's shown stays. A reconnect sends `rescan`.

## Tests

`cargo test -p file_view`: `src/tests.rs` opens files of a real `Host` and changes them on disk; `highlighter.rs` compares random edits with highlighting from scratch.
