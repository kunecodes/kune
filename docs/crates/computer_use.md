# computer_use

Lets an agent see and use the apps on this computer with a cursor of its own, without taking the person's mouse or focus. Windows only so far. The [host](host.md#using-apps) starts one `Agent` per thread and decides which apps it may use; the tools are in [`mcp`](mcp.md). The design follows [agent-desktop](https://github.com/vercel-labs/agent-desktop); no code of it is here.

## Map

Under `crates/computer_use`:

- `src/lib.rs`: `Agent`, the whole API, and its types. One `Agent` is one agent: its cursor and the elements it has seen.
- `src/outline.rs`: `Node`; `outline`, which turns a window's elements into the text agents read, with refs; `changes`, how two of them differ.
- `src/motion.rs`: `Path`, how the cursor moves; `Spring`, how its title follows.
- `src/error.rs`: `Error`; agents read its messages.
- `src/unsupported.rs`: the `Worker` of systems without one.
- `src/windows/`: the `Worker` for Windows (`mod.rs`), and what it's made of: `list.rs` (windows and their apps), `tree.rs` (reading elements), `act.rs` (clicking, writing, scrolling), `capture.rs` (screenshots), `cursor.rs` (showing cursors), `title.rs` (`Card`, the title beside one) and `paint.rs` (drawing them).
- `examples/mcp.rs`: tools over stdio, to try the crate with any agent outside Kune. It asks nobody before using an app.

## How it works

1. `Agent::start` spawns a thread that owns the `Worker`; every call is a job for it, so one agent's calls take turns and agents don't wait for each other. The cursor's calls (`stop`, `hide`, `set_title`, `set_look`) skip the queue: they go straight to the thread that draws it.
2. `Worker::look` gets the window's whole tree with one cached UI Automation request (`tree::read_once`), and `outline` numbers what it shows. An element keeps its number for as long as it's there (`tree::Key`), and numbers are never used again. `Worker::tell` remembers what the agent now knows.
3. `Agent::act` takes a list, so an agent needn't think between steps it's sure of: that's most of the time a task takes. `Worker::step` finds the ref's element (`find`), moves the cursor there and waits for it (`Cursor::travel`, quicker after the first), then asks the app itself to do it (`act::click_action`).
4. `Worker::settle` then reads the window until it stops changing and answers with `changes` against what the agent knew, so it needn't read again.
5. All agents' cursors are drawn by one thread (`Stage`). Each `Actor` says when it needs its next frame: at once while it moves or fades, and otherwise not until it has to hide (`REST` after the agent last used an app). `Agent::hide` hides it sooner; using an app again brings it back where it was.
6. `Agent::set_title` puts a few words beside the pointer: `Card::pose` works out how they look at a moment, and `Sprite::frame` draws that. A light passes over a title whose agent is `waiting` for the person. While there's a title the cursor doesn't hide by itself.
7. `Agent::stop` sets a flag that `Worker::going` checks before each step, between moving the cursor and acting, and while waiting. It stays set until `resume`, so a job that was about to start fails too.

## Changing things

- An action: a variant of `Action`, an arm in `Worker::step`, and what it does in `act.rs`. If it needs a new kind of element, a flag on `Node` and a word in `line` in `outline.rs`.
- A property of elements: add it to `PROPERTIES`, or reading it from the cache fails.
- The cursor's look: shapes in `paint.rs`, the title's movement in `title.rs`. It's only a pointer on purpose, and the title is for what the person has to know: a name or a mark that's always there looked bad. Colors come from `Look`, which Kune makes from its theme (`computer_use` in `crates/kune/src/local_host.rs`); `DARK` and `LIGHT` are for the example and tests.
- Another system: its own `Worker` next to `windows/`, chosen in `lib.rs`; then let it through in `computer_use` in `crates/kune/src/local_host.rs`, which offers the tools on Windows only. The switch in the settings (`computer_use_row`) shows everywhere, disabled on Linux.

## Gotchas

- This app's own windows, those of any copy of it included, count as not there (`list::is_own`): an agent could press Allow on its own request.
- An action that takes long to check or wait must call `going`, or stopping the agent isn't immediate.
- `SetAutoSetFocus(false)` is what keeps apps in the background. It's on by default, and every action would then bring its app to the front.
- Typing and key presses can't be done in the background: Windows gives them to the focused window, and Chromium ignores posted ones. `set_text` replaces a field's whole text instead.
- `Invoke` returns only when the app has handled the click. A classic button that opens a dialog would block reading that app until the dialog closes, so `press_native_button` posts what the button would send. Others that block give `Stop::Busy`.
- A dialog disables its owner's window but not the elements in it, and posted clicks still get through. `Worker::unblocked` is what stops the rest of a list from clicking behind a dialog that an earlier step opened.
- `find` compares an element's name with what the agent last read, since the app may have changed it. Lists reuse elements for other rows, so an item's name is part of its `Key`.
- Some elements have no ID (rows of classic lists), and get their parent's with their place in it.
- Classic checkboxes offer `Invoke` too, which does nothing: toggle first.
- Chromium builds its tree once someone asks and shows a fraction of it at first, so the first read of a window waits for it to settle.
- A Store app's window belongs to `ApplicationFrameHost`; `list::app` finds the app through a child window, which is missing for a moment after it opens. `Window::path` is `None` then, never the host's own: a yes to that would cover every Store app.
- Apps that draw their own interface without accessibility, like Kune and Zed, show almost nothing to `read`. Screenshots work, but there's no clicking by position.
- The cursor is above all windows, so it's drawn over whatever covers the window it works in. Screenshots leave it out.
- GDI fits small text to whole pixels, so `draw_text` draws it larger and averages. Geist is loaded for this process only.
- Apps running as administrator refuse with `Error::Denied`.

## Tests

`cargo test -p computer_use` covers the outline, the cursor's way, its title and its drawing. The rest needs a real desktop: the host has a test of the whole way (`an_app_is_used_once_the_user_allows_it_and_until_they_stop_it`, run with `cargo test -p host --lib an_app_is_used -- --ignored`), or build the example with `cargo build -p computer_use --example mcp` and give `target/debug/examples/mcp.exe <rrggbb> [light]` to an agent as an MCP server.
