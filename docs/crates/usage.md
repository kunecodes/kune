# usage

Draws and words a `UsageLimit`, so it reads the same everywhere it's shown. The numbers and forecasts are the [host](host.md#usage-and-its-forecast)'s; picking the limit that matters is `HarnessUsage::tightest` / `tightest_for` in `crates/protocol/src/model.rs`.

## Map

All in `src/lib.rs`. In both drawings the faint part is what will be used by the reset (`usage_at_reset`), and `usage_color` is how worried to look.

- `UsageMeters`: a bar per limit with its reset and forecast. Used by Providers' Usage section ([`settings_ui`](settings_ui.md)) and the rail's hover card ([`app_shell`](app_shell.md)).
- `usage_ring`: a ring for one limit. Used by the rail and the composer's notice ([`thread_view`](thread_view.md)).
- `usage_name`, `usage_state`, `usage_hint`: the notice's texts: which limit, how much of it is used, and when it resets or runs out.

## Gotchas

- It's its own crate because `thread_view` can't use `settings_ui`, which depends on it through `notifications` and `workspace`.
- Pass limits through `UsageLimit::at` first (`tightest` and `tightest_for` do), or one that has reset since the last check still looks used. `UsageMeters` does it itself.

## Tests

None. Check the texts in the app.
