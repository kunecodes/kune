# computer_use

Lets an agent see and use the apps on this computer with a cursor of its own, without taking the person's mouse or focus. A prototype: Windows only, and nothing in Kune uses it yet. The design follows [agent-desktop](https://github.com/vercel-labs/agent-desktop); no code of it is here.

## Map

Under `crates/computer_use`:

- `src/lib.rs`: `Agent`, the whole API, and its types. One `Agent` is one agent: its cursor and the elements it has seen.
- `src/outline.rs`: `Node`; `outline`, which turns a window's elements into the text agents read, with refs; `changes`, how two of them differ.
- `src/motion.rs`: `Path`, how the cursor moves; `Spring`, how its card trails behind.
- `src/error.rs`: `Error`; agents read its messages.
- `src/unsupported.rs`: the `Worker` of systems without one.
- `src/windows/`: the `Worker` for Windows (`mod.rs`), and what it's made of: `list.rs` (windows and their apps), `tree.rs` (reading elements), `act.rs` (clicking, writing, scrolling), `capture.rs` (screenshots), `cursor.rs` (showing cursors) and `paint.rs` (drawing them).
- `examples/mcp.rs`: the tools over stdio, to try the crate with any agent.

## How it works

1. `Agent::start` spawns a thread that owns the `Worker`; every call is a job for it, so one agent's calls take turns and agents don't wait for each other.
2. `Worker::look` gets the window's whole tree with one cached UI Automation request (`tree::read_once`), and `outline` numbers what it shows. An element keeps its number for as long as it's there (`tree::Key`), and numbers are never used again. `Worker::tell` remembers what the agent now knows.
3. `Agent::act` takes a list, so an agent needn't think between steps it's sure of: that's most of the time a task takes. `Worker::step` finds the ref's element (`find`), moves the cursor there and waits for it (`Cursor::travel`, quicker after the first), then asks the app itself to do it (`act::click_action`).
4. `Worker::settle` then reads the window until it stops changing and answers with `changes` against what the agent knew, so it needn't read again.
5. All agents' cursors are drawn by one thread (`Stage`). Each `Actor` says when it needs its next frame: at once while it moves, at `MARK_FRAME` while only its mark does, and none once it's hidden.
6. `Actor::paint` works out the `Pose` (where the card trails, how much of the name is out, how far the mark is) and `Sprite::frame` draws it. The name shows while the agent acts and tucks away `QUIET` later, leaving the mark.

## Changing things

- An action: a variant of `Action`, an arm in `Worker::step`, and what it does in `act.rs`. If it needs a new kind of element, a flag on `Node` and a word in `line` in `outline.rs`.
- A property of elements: add it to `PROPERTIES`, or reading it from the cache fails.
- The cursor's look: shapes in `paint.rs`, movement in `Actor::paint`. Colors come from `Look`; `DARK` and `LIGHT` copy Kune's themes until Kune passes its own.
- Another system: its own `Worker` next to `windows/`, chosen in `lib.rs`.

## Gotchas

- `SetAutoSetFocus(false)` is what keeps apps in the background. It's on by default, and every action would then bring its app to the front.
- Typing and key presses can't be done in the background: Windows gives them to the focused window, and Chromium ignores posted ones. `set_text` replaces a field's whole text instead.
- `Invoke` returns only when the app has handled the click. A classic button that opens a dialog would block reading that app until the dialog closes, so `press_native_button` posts what the button would send. Others that block give `Stop::Busy`.
- A dialog disables its owner's window but not the elements in it, and posted clicks still get through. `Worker::unblocked` is what stops the rest of a list from clicking behind a dialog that an earlier step opened.
- `find` compares an element's name with what the agent last read, since the app may have changed it. Lists reuse elements for other rows, so an item's name is part of its `Key`.
- Some elements have no ID (rows of classic lists), and get their parent's with their place in it.
- Classic checkboxes offer `Invoke` too, which does nothing: toggle first.
- Chromium builds its tree once someone asks and shows a fraction of it at first, so the first read of a window waits for it to settle.
- A Store app's window belongs to `ApplicationFrameHost`; `list::app` finds the app through a child window, which is missing for a moment after it opens. Don't decide what an agent may use by that name alone.
- Apps that draw their own interface without accessibility, like Kune and Zed, show almost nothing to `read`. Screenshots work, but there's no clicking by position.
- The cursor is above all windows, so it's drawn over whatever covers the window it works in. Screenshots leave it out.
- The mark's line and timing in `paint.rs` copy `ui`'s `mark_spinner.rs`, which needs GPUI. Change them together.
- The card may trail by `LEASH` at most, and a frame's picture has room for just that.
- GDI fits small text to whole pixels, so `draw_text` draws it larger and averages. Geist is loaded for this process only; characters it lacks come from Windows' own fonts.
- Apps running as administrator refuse with `Error::Denied`.

## Tests

`cargo test -p computer_use` covers the outline, the cursor's way and its drawing. The rest needs a real desktop: build the example with `cargo build -p computer_use --example mcp` and give `target/debug/examples/mcp.exe <label> <rrggbb> [light]` to an agent as an MCP server.
