# html_page

HTML pages agents make with Kune's `render_html` tool ([`mcp`](mcp.md)), live in a tab of the right sidebar. Windows only so far, on WebView2 through `lb-wry`; elsewhere (`EMBEDS` is false) its card in the chat opens the browser.

## Map

- `src/lib.rs`: `Page` (what to show), `HtmlPage` (the tab's view), `open_in_browser`, `is_open`, `init`, and `sync`, which puts the pages' windows in place.
- `src/picture.rs`: `PagePicture`, the picture on a page's card: makes it (`ask`, `work`, `Maker`), keeps it (`keep`) and saves it in `paths::page_pictures_dir`.
- `src/native.rs`: `build`, `picture`, `Native` (one web view and its window), `Place` (where it goes and what's cut out of it), `listen` (focus, shortcuts, links).
- `src/offline.rs`: what keeps a page off the network (`POLICY`, `NO_RTC`), and `standalone`, the page as a file for the browser.

## How it works

1. `tools::shown_page` in [`thread_view`](thread_view.md) reads the page from the call's own input, so the host stores nothing extra and it works for remote threads. Its card (`attachments::page_card`) sends `ThreadViewEvent::OpenPage` → `WorkspaceEvent::OpenPage` → `Workbench::open_page` → `RightSidebar::open_page`.
2. `HtmlPage` builds its web view when it's first drawn, behind a spinner. `Native::prepare` has it draw left of the window, and it's shown once it's loaded and `Native::painted`, or after `LOAD_TIMEOUT`.
3. The web view is a child window above everything GPUI draws. `HtmlPage::place` notes where it belongs, and `sync`, deferred by `sync_pages` in `app_shell` in every frame, moves it there once the frame is drawn. A page that isn't drawn is hidden.
4. `ui::covers` lists what floats in the window. `Native::cut` cuts those places out of the page's window, so menus and toasts show over it; under a modal the page is hidden.
5. `is_open` lights the card of the page on screen. The chat is drawn before the page is and may be cached, so `sync` notes what was drawn (`note_open`) and refreshes the window when that changed.
6. Focus goes both ways: a click in the page focuses its `focus_handle`, and losing that gives the keyboard back to the app's window.
7. Whenever a page is shown, `make_room` looks at the others, the one shown longest ago last. Past `MAX_AWAKE` they're suspended: they keep what's in them, but their scripts stop until they're shown. Past `MAX_LIVE` they're closed and start over.

**Pictures.** `PagePicture` asks for its picture the first time it's drawn, so only cards that come into view get one. `work` takes them one at a time: from the file if there is one, named by the page's hash and the theme, else from `native::picture`. That builds a web view, puts it left of the window (`Native::pose`), waits for the page to load and settle, takes a screenshot and closes it. One that fails or takes too long shows a globe until the next start.

## Gotchas

- A page runs for its picture before the user opens it. It's as offline as ever, muted, and `POSE` takes away its dialogs.
- WebView2 doesn't draw a hidden page, so for a picture, or to be ready before it's seen, it has to be shown out of sight.
- A web view that hasn't drawn yet is an empty box, which flashes. That's why a page waits for `painted`, not just for `Event::Loaded`.
- `LOAD_TIMEOUT` isn't only for slow pages: one that calls `alert` while it loads waits for an answer, so it has to be seen.
- Showing or moving a new web view pumps messages too: call `prepare` and `pose` from the task, never inside an `update`.
- Build only with `build_as_child_async` in a foreground task. wry's blocking build pumps messages inside GPUI's update, which panics.
- A dropped or failed build leaves wry's empty child window over the app, where it takes clicks. So the task is detached, and `remove_leftovers` clears up after a failure.
- `POLICY` keeps a page offline: an agent without network access must not get it through a page. Only a click opens a link, in the browser. WebRTC gets past a policy, so `NO_RTC` removes it.
- In a browser nothing stops a script from going to another address with what's in the page, which the policy doesn't cover. So `standalone` puts the page in a sandboxed frame that the policy holds too. The frame has no storage of its own; `IN_FRAME` stands in for it.
- GPUI doesn't see clicks and keys in a page. `pass_click` repeats a click so that menus close, and `is_shortcut` decides which keys go to the app.
- `lb-wry` is built on older `webview2-com` and `windows-core` than the rest of the workspace; keep the three versions in step.
- Tabs with pages aren't saved.

## Tests

`cargo test -p html_page`: what's cut out, which keys are shortcuts, which links open, that a page can't break out of its frame in the exported file, and that pictures are saved small and per theme. Without `init` no web view is made, which other crates' tests rely on.
