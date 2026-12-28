# terminal

A terminal you can type into: `TerminalView`, used by the right sidebar in [`app_shell`](app_shell.md). The shell itself runs on the [`host`](host.md#a-terminal), so it works the same on another device; this crate turns its output into a screen and what the user does into input.

The emulation is `alacritty_terminal`'s. Its own PTY and event loop aren't used. (`gpui-terminal`, which wraps the same crate, is tied to an older GPUI and has no scrollback or selection.)

## Map

- `src/lib.rs`: `init`: the `Copy`, `Paste`, `Clear` and `Close` commands in the `Terminal` context, and `SHELL_KEYS`.
- `src/view.rs`: `TerminalView` and its `TerminalViewEvent`s: focus, mouse, selection, scrolling, IME (`EntityInputHandler`), the context menu and the bar for a shell that ended (`notice`).
- `src/emulator.rs`: `Emulator`, around alacritty's `Term` and parser: `feed`, `resize`, scrolling, selecting, and `signals`, what the output asks of the view.
- `src/grid.rs`: `Frame`, everything on screen for one frame; `Metrics`, the size of a cell; the font and its fallbacks.
- `src/boxes.rs`: box drawing, blocks and prompt separators, drawn as shapes.
- `src/palette.rs`: `Palette`: a cell's color from the theme, xterm's 256 or the program's own; `readable`.
- `src/keys.rs`: `encode`, what a key sends; `paste`. `src/mouse.rs`: `report`, what a program that listens to the mouse is sent. `src/links.rs`: `at`, the link under the pointer.

## How it works

**Starting.** `TerminalView::layout` runs in the canvas' prepaint, as only then the size is known. The first time, `fit` calls `start` → `Client::open_terminal`. Later sizes go to the emulator and the shell together, after `RESIZE_DELAY`.

**Output.** `client`'s `TerminalEvent::Output` → `on_terminal_event` → `Emulator::feed` → `respond`, which sends replies, sets the title and copies (OSC 52). Then the view notifies, and the next frame is built from the grid: `Frame::new`, `Frame::paint`.

**Input.** A key first goes to `key_down`. What `keys::encode` knows is sent from there; everything else comes back as text through `replace_text_in_range`, which has layouts, dead keys, AltGr and IMEs sorted out. Both end in `type_in`, which also scrolls down and drops the selection.

**Mouse.** A program that asked for the mouse gets it (`report`), unless shift is held. Otherwise a drag selects: words on a double click, lines on a triple one, a block with alt. With the platform's modifier held, links are underlined and open. The wheel scrolls back, or sends arrow keys in a full-screen program without mouse support.

**Scrollbar.** `ui`'s `ScrollArea`. `layout` first follows it if the user moved it (`shown_offset`), then publishes where the emulator stands.

**Settings.** `layout` reads `terminal_font_size` and the cursor (`cursor_look`) every frame, so open terminals follow. The cursor is only alacritty's default: a program that asks for its own keeps it. The shell is the host's business.

**The folder.** The host says where the shell is (`TerminalEvent::Folder`). `TerminalView::folder` keeps it, `FolderChanged` has the sidebar save it, and `restart` starts the new shell there.

**The end.** After exit code 0 it emits `Exited`, and the sidebar closes the tab. Otherwise the output stays, with a bar that says why and starts a new shell, as Enter does.

## Changing things

- **A shortcut in the terminal**: an action and its command in `lib.rs`, then `.on_action` in `TerminalView::render`.
- **An app shortcut that should work, or stop working, inside a terminal**: `SHELL_KEYS` has the keys taken from the app.
- **A key's sequence**: `special` or `control` in `keys.rs`.
- **Something the output asks for**: alacritty's `Event` → a `Signal` in `Emulator::signals` → `TerminalView::respond`.
- **A character that should meet its neighbours**: `shape` in `boxes.rs`.
- **The 16 colors**: `terminal` in the [theme](theme.md) files.

## Gotchas

- Replayed output must never be answered. After a reconnect the host sends output again that asks things (`ESC [ 6 n`), and a second answer would end up typed into the shell. `signals` leaves replies out while `replay` is set.
- On Windows nothing starts until the first such question is answered: ConPTY asks where the cursor is, and waits. So a view that isn't fed can't be used to start a shell.
- `SHELL_KEYS` are bound with `cx.bind_keys` and `NoAction`, not through `keymap`: they aren't commands. A `NoAction` in the deeper `Terminal` context keeps the app's binding from running, and the key goes on to `key_down`.
- The cell's width is the font's exact advance, fractions included. GPUI only moves glyphs that are off by more than a pixel, so with a rounded width a line of text drifts away from its cells.
- `TextSystem::descent` is negative, `ShapedLine`'s `descent` positive.
- Only letters the font has share a shaped line (`Batch`). Anything else (CJK, emoji, icons) can be wider than its cell and is shaped alone. Fallback fonts have their own height, so `aligned` puts every line on the same baseline.
- Programs put default text on the 16 colors, which are light in the dark theme: `Palette::readable` swaps text that would be hard to read. Only there, since a program that picks both colors itself means them.
- A program can hold its drawing back (mode 2026). If it never says it's done, `flush_at` shows it anyway.
- Clearing is half the shell's job: only it knows where its prompt goes, so `clear` drops the scrollback and sends Ctrl+L.
- The clipboard can be written by the output (OSC 52), never read. Links open only with a scheme from `SCHEMES`: the output of a program isn't to be trusted with more.
- In brackets, a paste loses its escape characters. Otherwise it could end the brackets and have the rest run as if typed.

## Tests

`cargo test -p terminal`: unit tests beside the code, and `tests/shell.rs`, which types into a real shell on a real `Host`.
