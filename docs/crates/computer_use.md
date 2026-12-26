# computer_use

Lets an agent see and use the apps on this computer with a cursor of its own, without taking the person's mouse or focus. On Windows and macOS. The [host](host.md#using-apps) starts one `Agent` per thread, once the person lets the thread use their apps; the tools are in [`mcp`](mcp.md). The design follows [agent-desktop](https://github.com/vercel-labs/agent-desktop); no code of it is here.

## Map

Under `crates/computer_use`:

- `src/lib.rs`: `Agent`, the API, and its types; `apps` and `block`, for the person's blocked apps. One `Agent` is one agent: its cursor and the elements it has seen.
- `src/outline.rs`: `Node`; `outline`, which turns a window's elements into the text agents read, with refs; `changes`, how two of them differ; `signs`, to know elements that come back.
- `src/sketch.rs`: `Sketch`, how a window roughly looks, to tell whether it still shows the same page.
- `src/view.rs`: `View`, from a spot in a picture to one on the screen.
- `src/motion.rs`: `Path`, how the cursor moves, at a `Pace`, and strokes (`curve`, through an agent's points); `Spring`, how its title follows.
- `src/names.rs`: `find`, which app is meant by part of its name; `is_name`, whether a program's description is one.
- `src/cursor.rs` (showing cursors: `Cursor`, `Stage`, `Actor`), `src/title.rs` (`Card`, the title beside one) and `src/paint.rs` (`Sprite`, drawing them): the same on every system, which gives them a `Screen` to wait with, a `Layer` to show a picture in, `density`, `animations` and `draw_text`.
- `src/taps.rs`: `Taps`, what counts as escape pressed twice.
- `src/keys.rs`: `Keys::parse`, reading shortcuts like `ctrl+s`, and `Chord::reaches_out`, those agents may not press.
- `src/error.rs`: `Error`; agents read its messages.
- `src/unsupported.rs`: the `Worker` of systems without one.
- `src/windows/`: the `Worker` for Windows (`mod.rs`), and what it's made of: `list.rs` (windows and their apps), `apps.rs` (`App`, one in the start menu: which windows are its, and launching it; `known_apps`, what the person can block, and `block`), `open.rs` (`Worker::open`; `Front`, keeping the person's window in front meanwhile), `tree.rs` (reading elements), `act.rs` (clicking, writing and scrolling elements), `mouse.rs` (`Hit`, clicking, dragging and scrolling at a position), `keyboard.rs` (`Keyboard`, typing and shortcuts), `capture.rs` (`Frame`, a window's picture with its open menus and dialogs, and `Seen`, what was where in it), `order.rs` (`Stand`, putting a window back that raised itself; `sleeps`, whether its picture may be old), `screen.rs` (`Screen`, `Waker` and `Layer`, what cursors are shown with), `escape.rs` (`Escapes`, hearing escape pressed twice) and `text.rs` (`draw_text`).
- `src/macos/`: the `Worker` for macOS (`mod.rs`, by the same steps as Windows'), and what it's made of: `ax.rs` (`Element` and `Value`, accessibility's calls), `list.rs` (`Handle`, a window as both accessibility and the window server have it; `Running`, an app), `apps.rs` (`App`, one that can be opened; `known_apps`, `block`; `TERMINALS`; `PROMPTS`, the system's own questions), `access.rs` (`has`, `check` and `open_settings`, for `Access`, the permissions), `open.rs` (`Worker::open`; `Front`), `tree.rs` (reading elements; `wake`, for Chromium's pages), `peek.rs` (`Peek`, keeping covered pages awake), `act.rs` (clicking and writing elements), `mouse.rs` (`Hit`), `keyboard.rs` (`Keyboard`; `shortcut`, what a shortcut is on a Mac), `front.rs` (`bring`; `Stand`, putting windows back), `capture.rs` (`Frame`, `Look` and `Seen`), `screen.rs` (`Screen`, `Waker` and `Layer`), `escape.rs` (`Escapes`), `text.rs` (`draw_text`) and `area.rs` (`Area`, in points from the main display's top left).
- `examples/mcp.rs`: tools over stdio, to try the crate with any agent outside Kune. It asks nobody first.

## How it works

1. `Agent::start` spawns a thread that owns the `Worker`; every call is a job for it, so one agent's calls take turns and agents don't wait for each other. The cursor's calls (`stop`, `stop_on_escape`, `hide`, `set_title`, `set_look`) skip the queue: they go straight to the thread that draws it.
2. `Worker::look` gets the window's whole tree (`tree::read_once`; on Windows with one cached UI Automation request), and `outline` numbers what it shows. An element keeps its number for as long as it's there (`tree::Key`), and numbers are never used for another one. Apps like Excalidraw remove a panel and make it anew; its elements get their old numbers back if everything around them has the same names (`signs`), and `changes` only counts them. `Worker::find_again` looks for them when a step of a list needs one. `Worker::tell` remembers what the agent now knows.
3. `Agent::act` takes a list, so an agent needn't think between steps it's sure of: that's most of the time a task takes. `Worker::step` finds the ref's element (`find`), moves the cursor there and waits for it (`Cursor::travel`, quicker after the first), then asks the app itself to do it (`act::click_action`).
4. `Worker::settle` then reads the window until it stops changing and answers with `changes` against what the agent knew, so it needn't read again.
5. All agents' cursors are drawn by one thread (`Stage`). Each `Actor` says when it needs its next frame: at once while it moves or fades, and otherwise not until it has to hide (`REST` after the agent last used an app). `Agent::hide` hides it sooner; using an app again brings it back where it was.
6. `Agent::set_title` puts a few words beside the pointer: `Card::pose` works out how they look at a moment, and `Sprite::frame` draws that. A light passes over a title whose agent is `waiting` for the person. While there's a title the cursor doesn't hide by itself.
7. `Type` and `Press` are the only actions that need the person's focus, on a Mac only shortcuts with ⌘. `Worker::send_keys` takes the `Keyboard`: it waits until the person pauses, brings the app to the front and gives the focus back when dropped. While it waits, the title says what the person can do about it (`Busy`): pause, or nothing if another agent is typing. Several such actions in a row share it; any other action, and the end of the list, gives it back first.
8. A `Place` is an element or a `Spot` in the agent's latest picture of a window. `Worker::use_spot` turns a spot into a point on the screen (`capture::Seen::find`, which fails if the window's size or what's at that spot has changed), finds the window that gets it (`mouse::hit`) and posts it mouse messages. Double and right clicks on elements go the same way, to the element's middle.
9. After actions by position, `Worker::picture_after` waits until the window looks still and answers with a new picture and whether anything changed, so agents needn't ask for one. So it does for keys in a window that the agent has only seen in pictures.
10. The person may switch tabs between an agent's picture and its click. So `Worker::check_page` compares the window with that picture right before a click or drag by position, and before keys in a window the agent has only seen (`capture::Seen::check`). If most of it is something else, the action fails with `Error::OtherPage`, and the answer has a new picture, as it does for the other errors about old pictures.
11. `Agent::stop` sets a flag that `Worker::going` checks before each step, between moving the cursor and acting, and while waiting. It stays set until `resume`, so a job that was about to start fails too.
12. Escape twice, in any app, stops every agent whose cursor shows and that has `Agent::stop_on_escape`. `Escapes` listens on the thread that draws the cursors, which then sets the agent's flag, runs its callback and hides it.
13. `Worker::open` finds the app in the start menu (`apps::find`), then tells its windows, restores one if all are minimized (`Worker::restore`), or launches it and waits (`Worker::start`) until its windows have stayed the same for a moment. Windows go behind the others, and while it waits `Front::keep_from` gives the front back whenever the app takes it, unless the person pressed something just before.

## Changing things

- An action: a variant of `Action`, an arm in `Worker::step`, and what it does in `act.rs`. If it needs a new kind of element, a flag on `Node` and a word in `line` in `outline.rs`.
- A property of elements: add it to `PROPERTIES`, or reading it from the cache fails.
- The cursor's look: shapes in `paint.rs`, the title's movement in `title.rs`. It's only a pointer on purpose, and the title is for what the person has to know: a name or a mark that's always there looked bad. Colors come from `Look`, which Kune makes from its theme (`computer_use` in `crates/kune/src/local_host.rs`); `DARK` and `LIGHT` are for the example and tests.
- Another system: its own `Worker` next to `windows/`, chosen in `lib.rs`, where `SUPPORTED` then lets it through in Kune (`computer_use` in `crates/kune/src/local_host.rs`) and turns on the switches in the settings (`crates/settings_ui/src/apps.rs`).
- A permission macOS wants: a variant of `Access`, an arm in `access.rs`, and `access::check` where it's needed. The settings show a row for each that's missing.

## Gotchas

- This app's own windows, those of any copy of it included, count as not there (`list::is_off_limits`): an agent could press Allow on its own request. So do those of blocked apps.
- `KnownApp::covers` tells which windows are a blocked app's, by ID or program. It's wider than `App::owns`: blocking a browser also blocks the websites installed as apps with it. `block` is for the whole process, so nothing that looks at windows needs to be told.
- An action that takes long to check or wait must call `going`, or stopping the agent isn't immediate.
- `SetAutoSetFocus(false)` is what keeps apps in the background. It's on by default, and every action would then bring its app to the front.
- Typing and key presses can't be done in the background: Windows gives them to the focused window, and Chromium ignores posted ones. `set_text` replaces a field's whole text instead.
- Posted mouse messages don't move the person's mouse, but not every app listens to them (`Hit::hears`). Win32, WinForms, Chromium and GPUI do. Store apps and WinUI don't, so there a click uses the element at that spot, or fails with `Error::OnlyRealMouse`; Paint's canvas can't be drawn on. WPF hears them but asks where the real mouse is, so its elements go first, and drags fail. Games that ask Windows where the mouse is see the person's: agents only learn that nothing changed.
- WinForms makes a click of a press only if no other window covers that spot, so its elements go first too (`Hit::prefers_elements`).
- A drag that turns into a drag and drop follows the person's real mouse, and would drop there. `Hit::cancel_drag_and_drop` looks for the window Windows runs those with after every step, and sends it an escape.
- Windows sends `WM_LBUTTONDBLCLK` only to windows whose class asks for it (`CS_DBLCLKS`). Others, like GPUI's, count clicks themselves and need a second plain one.
- Chromium hands the wheel to whatever window shows at that spot, which may be another app's. So while it's covered there, `Hit::loses_wheel` keeps the wheel from it, and its scroll area is asked instead. Its inner windows pass messages on, some twice, so they go to the outer one.
- Some apps raise themselves when clicked, over the person's windows, without taking the focus: Chromium does at its first click. `Stand::put_back` undoes it a few milliseconds later.
- Apps are opened by their start menu entry only, never by a path: a path could be any script. Console programs and terminals are refused (`App::launch`), as an agent could type commands there past the approval its own need. One that's open already can still be used.
- The start menu's list also has websites, documents and Steam's games (`steam://` links); `apps::read` leaves out what has no program.
- `Window::app` is what the program calls itself (`list::called`), or its file's name if that isn't a name. It's for reading only: compare apps by path or app user model ID.
- Programs don't tell apps apart: Helium's is `chrome.exe`, and websites installed as apps run in their browser's. So `App::owns` goes by app user model ID first. A new window that nothing ties to the app counts as its own after `GUESS_AFTER`: scripts run in a program from elsewhere.
- The start menu's list is kept (`LISTED`) and read again when a name isn't in it. A window without a title bar may be a splash, so `Worker::start` waits longer for what follows it.
- Windows gives up on starting a Store app that loses the front before it shows: its window stays cloaked, and it's suspended for good. So `Front::keep_from` leaves the front to a cloaked window for up to `HIDDEN_LIMIT`, and what the person types in that half a second is lost.
- The shell needs a single-threaded COM apartment and can hang, so listing and launching have a thread of their own (`in_shell`).
- An app that was just opened behind maximized windows and draws with Chromium hasn't drawn anything yet, so its picture is empty.
- Browsers and Electron apps don't draw while other windows cover them fully. They still take clicks, but their pictures are old (`Screenshot::stale`); nothing from outside makes them draw but uncovering them.
- `Sketch::is_other_page` weighs what changed against what the window showed, since two white pages differ only in their text. With the same title it takes more, or an agent drawing one big shape on an empty canvas would count as another page. What an action changes at once is its own doing (`Seen::follow`), unless the title changed too.
- Games and videos never look the same for long. A window that still looks different right after a refusal gave the agent a new picture is let through from then on (`Seen::moves`), until its title changes.
- `order::has_pressed` tells the person bringing a window to the front from the app doing it. A moving mouse isn't enough: it's often just resting over that window.
- Many apps look at the mouse once a frame, so a stroke (`Path::stroke`) takes at least a frame for each point, and `Hit::drag` sends every point it passed between two steps. Drawing apps also smooth strokes: a fast one is cut off at its corners and doesn't reach its end, so a closed shape isn't filled. `LAST_STEPS` slows it down there.
- An element's sign has the names beside it on purpose: a "Delete" that comes back beside another mail must not get the old ref.
- What an agent types must never land in another app: `Keyboard::focused` compares the front window's app before every piece of text and every shortcut. By app and not by process, as Store apps share `ApplicationFrameHost`.
- Shortcuts that reach outside the app are refused, as they would act on whatever the person is doing: `win+r` runs anything. Shortcuts that other apps have registered can't be known; the check before the next one stops at what they opened.
- `Escapes` only listens while a cursor shows, so what the person types otherwise never gets here. It uses raw input and not a hook: a hook makes every key on the computer wait for it. The app in front gets the escapes too.
- An agent's own escapes don't count: they come from no device while the keyboard is taken (`keyboard::in_use`). Having no device isn't enough by itself, as remapping tools send keys that way too.
- Windows doesn't pass on keys pressed in an app running as administrator, so escape doesn't stop agents from there.
- One `SendInput` call can't be interrupted by the person's own keys, so a shortcut goes in one, modifiers up again included.
- Keys an app hasn't read when the focus moves on are lost, and slow apps take a while. So `Keyboard::send_and_wait` ends each piece with an unassigned key (`MARKER`) and waits until the app has read it, which threads that share their input can see. Where that doesn't show, it waits `READ_GUESS`.
- Reading a key isn't handling it. Notepad's editor (`RichEditD2DPT`) reads keys at once, but only later looks up which character each one was, whether Ctrl is still down and whether Enter is. Sent quickly, text came out as its last character over and over, and ctrl+s typed an s. It also drops characters that come soon after a key, one at a time or as posted `WM_CHAR`s. So `Keyboard::write` gives that editor its text with `EM_REPLACESEL` (`insert`), and `Keyboard::press_one` holds every shortcut for `HOLD`. Other apps get real keys, one character at a time.
- `Keyboard::write` compares the field's text in the end and fails with `Error::Differs`, so that an agent isn't told "Done" about garbled text. `Worker::focused_text` has none for Chromium, whose text follows late, for passwords, and for apps without a `ValuePattern`, so there it goes unnoticed.
- Known problem: in Clock's "Add new timer" dialog, ctrl+a and delete in the name field closed the dialog. Why isn't known, nor whether other Store apps do it.
- Windows lets only the process with the latest input change the front window, so `to_front` sends an empty mouse move first. It counts as input, and so do an agent's keys: `OURS` keeps them from looking like the person's.
- `Invoke` returns only when the app has handled the click. A classic button that opens a dialog would block reading that app until the dialog closes, so `press_native_button` posts what the button would send. Others that block give `Stop::Busy`.
- A dialog disables its owner's window but not the elements in it, and posted clicks still get through. `Worker::unblocked` is what stops the rest of a list from clicking behind a dialog that an earlier step opened.
- `find` compares an element's name with what the agent last read, since the app may have changed it. Lists reuse elements for other rows, so an item's name is part of its `Key`.
- Some elements have no ID (rows of classic lists), and get their parent's with their place in it.
- Classic checkboxes offer `Invoke` too, which does nothing: toggle first.
- Chromium builds its tree once someone asks and shows a fraction of it at first, so the first read of a window waits for it to settle.
- A Store app's window belongs to `ApplicationFrameHost`; `list::app` finds the app through a child window, which is missing for a moment after it opens. It's an "Unknown app" then, and can't be typed in: by the host's own name, every Store app would count as the same one.
- Apps that draw their own interface without accessibility, like Kune and Zed, show almost nothing to `read`. They're used by position.
- `PrintWindow` gives plain black where a menu has a shadow or round corners, and all black for one that's closing. `capture::lay` leaves out the black that touches the edge.
- Positions for apps that Windows scales (`mouse::logical`) haven't been tried on a real one.
- The cursor is above all windows, so it's drawn over whatever covers the window it works in. Screenshots leave it out.
- GDI fits small text to whole pixels, so `draw_text` draws it larger and averages. Geist is loaded for this process only.
- Apps running as administrator refuse with `Error::Denied`.


### On a Mac

Only public calls are used. What they do in the background isn't documented, so this is what was measured, on macOS 27:

- Permissions: Accessibility for everything, Screen Recording for pictures. macOS asks whichever app it holds responsible: Kune, also for what's started from its terminals. Nothing prompts by itself; `Error::NoAccess` tells the agent, and the settings the person. macOS 27 calls Accessibility "Device Control and Data Access" (`access::name`).
- A grant goes with the app's signature. Signed ad hoc, that's a hash of the build, so a rebuilt bundle and an update are another app to macOS. If System Settings still shows Kune as on, remove it there with the minus and add it again. A Developer ID signature stays the same through updates ([signing](updater.md#making-a-release)).
- `bun scripts/dev.ts` keeps the grants through rebuilds, as it starts the program itself, not its bundle: macOS then goes by the app the terminal is in, so allow that one. `Kune Dev.app` opened from the Finder needs its own after every build.
- `CGEvent::post_to_pid` reaches covered windows without moving the mouse or taking the front, but only with events made by `NSEvent` for a window number (`Hit::event`). Its place is counted from the window, from the bottom. Setting the event's location afterwards loses it.
- AppKit drops the first click on a window that isn't in front, going by a click count of 1. So `Hit::tap` sends a single click with 0, or 3 on a web page, where 0 makes no `click` and 2 is a double one. Of a pair it lets both through. A press through accessibility (`act::click`) goes first anyway.
- Which buttons are down is the real mouse's state, for everyone. So a page sees `buttons` 0 while an agent drags: selecting text works, but sliders and canvases that look at it stop at the first step. A drag and drop follows the real mouse, so `Hit::cancel_drag_and_drop` ends it once something new is on the drag pasteboard.
- Keys go to an app's main window whichever has the focus, and without taking the front. `Keyboard::aim` makes the window that. A Chrome that was never in front has one, but drops keys until it's set; its app then has no `AXFocusedUIElement`. Setting it raises the window, so `Stand::put_back` has to raise all those that were over it, one after another.
- An app that isn't in front turns off its menu, so shortcuts with ⌘ do nothing there, unless they move the caret. For those `Keyboard::go_front` brings it to the front until the keyboard is dropped. A system dialog that's open can keep the front; they fail then.
- Agents write shortcuts like on other systems: `shortcut` makes ⌘ of ctrl, and ⌥ where a Mac moves by words. `cmd` works too. Home and end only scroll on a Mac, so in texts they go to the line's ends.
- Which key makes a letter depends on the layout, and AppKit asks the main thread for it. So `Keyboard::press` hangs in a program whose main thread takes no events, like a plain test.
- Chromium puts a page to sleep once other windows cover all of it: elements and pictures stay as they were, and one that was never seen has none. A single point that shows wakes it. So `Peek` moves such a window as little as that takes, until the call ends. With nothing free on any screen, as beside a full-screen app, it stays asleep. Whether a window is see-through can't be asked, so `free` skips screen-wide ones of helpers without a Dock icon, which dim or blur. Apps that draw themselves stop drawing too, GPUI's for one (`tree::draws_itself`). AppKit's and SwiftUI's go on.
- Chrome builds a page's tree once its app was asked for its role, Electron when `AXManualAccessibility` is set. Until `AXEnhancedUserInterface` is set, and two seconds more, Chrome loses every press and says nothing (`tree::wake`). It answers that with an error, but does it. Electron's elements don't say that they can be pressed, so they get the mouse.
- Accessibility's windows don't tell their IDs, as the call for it isn't public. `list::handles` matches them by place and title, and keeps what it found (`KNOWN`).
- `NSRunningApplication` sometimes doesn't know an app that runs, for a few milliseconds. Taken at its word, an agent's refs would be gone (`list::running`).
- An open context menu takes the keyboard's focus from the person until it's closed. Escape closes it.
- The system's own questions (`PROMPTS`) count as not there, like Kune's windows: an agent could allow itself something.
- An app's menu bar isn't in what `read` gives. Its commands have shortcuts.
- ScreenCaptureKit is loaded when it's first needed, as Kune runs on systems without it; pictures need macOS 14. It aborts the process if nothing has talked to the window server before (`is_available`). macOS asks the person now and then whether Kune may go on taking pictures without its own picker; they work meanwhile.
- The cursors are windows, and those are for the main thread. `Layer` only leaves there what to show.
- `Escapes` is an event tap that only listens. While a password field has the focus, macOS may keep keys from it.
- Another space's windows aren't listed, like another desktop's on Windows.

## Tests

`cargo test -p computer_use` covers the outline, the cursor's way, its title and its drawing. `cargo test -p computer_use --test keyboard -- --ignored` types in a small window of its own and in a new tab of Notepad, and takes the keyboard for a few seconds. Ask the person first. `cargo test -p computer_use --test mouse -- --ignored` clicks and drags in a small window of its own, and leaves the mouse and keyboard alone. `cargo test -p computer_use --test open -- --ignored` opens Character Map and Calculator, and does too. On a Mac, `cargo test -p computer_use --test macos -- --ignored [part of a check's name]…` does all of that with a small window of its own (`tests/macos/fixture.swift`, which writes down what it hears), Calculator and a Chrome with a profile of its own, and checks after each that the mouse, the front app and the order of windows are as before. `shortcuts` and `escape` bring its window to the front for a moment. It has a runner of its own (`CHECKS` in `live.rs`), as the cursors need the main thread. The rest needs a real desktop too: the host has a test of the whole way (`an_app_is_used_until_the_user_stops_it`, run with `cargo test -p host --lib an_app_is_used -- --ignored`), or build the example with `cargo build -p computer_use --example mcp` and give `target/debug/examples/mcp <rrggbb> [light]` to an agent as an MCP server.
