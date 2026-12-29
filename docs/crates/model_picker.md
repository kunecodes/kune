# model_picker

The chip and card that pick a model, its effort and fast mode. Used by the composer (`ThreadView::model_picker` in [`thread_view`](thread_view.md)) and by the text generation model in [`settings_ui`](settings_ui.md) (`categories.rs`).

## Map

Everything is in `src/lib.rs`:

- `ModelPicker`: the builder callers use, a `RenderOnce`. `Props` is what it was given for this frame; `State` is kept per element ID with `use_keyed_state` (open, search, highlighted row, side card, scroll).
- `chip`, `slim_chip`: the default triggers. Both draw `mark`, `model_word` and `effort_word`, which animate a change with `IconSwap` and `Roll` from [`ui`](ui.md). A caller's own goes in `ModelPicker::trigger` and gets a `TriggerState`.
- `State::rows` (starred first, then each harness's), `State::shown` (after the search), `State::card`, `State::row`, `State::footer_row` (fast mode, effort), `State::side_card` (their choices).
- `State::pick` (a model), `State::change` (the same harness's config), `State::toggle_star` (`settings.starred_models`).
- `harness_mark` and `effort_label` are also used by the sidebar, settings and `thread_view`.

## How it works

- The config shown is fitted to the harness (`HarnessInfo::fit` in [`protocol`](protocol.md)), so one without a pick shows what will really run. `on_change` gets the whole new config, fitted again.
- With `switchable`, every given harness's models are listed and picking another harness's calls `on_switch` with the config fitted to it. Effort, fast mode and access carry over where it takes them.
- `model_only` leaves out fast mode and effort and closes on a pick. Otherwise the card stays open, so the effort can be set next.
- `on_open` is called whenever the card opens; the composer looks for local models then.
- The picker saves nothing but stars. Callers do the rest, like `ThreadView::pick_model`, which also sets the defaults for new threads.

## Changing things

- Another option of a model (like fast mode): the fields on `RunConfig` and `ModelInfo` and the rule in `HarnessInfo::fit` ([`protocol`](protocol.md)), then `SideCard`, `State::footer_row` and `State::side_card` here, and both chips if they should show it.
- Another effort: `Effort` in `protocol`, then `effort_label`.
- Which models there are comes from the host (`models.rs` under `crates/host/src/harness/`).

## Gotchas

- Tabs and opening on the picked model scroll by `PITCH`, which must stay `ROW` plus `ROW_GAP`.
- The popover focuses its own panel on opening and on presses inside, so the search takes focus back afterwards (`focus_search`, and the card's `on_mouse_down`).
- Outside clicks are handled in `State::card`, not by the `Popover`: the side card is drawn outside the panel and must count as inside.
- A harness without models shows nothing at all, so `ThreadView::harness_config` puts a thread's own model in when its local server is down.
- Keys only work after `init`, which `thread_view::init` calls.

There are no tests of the card. `a_picked_model_and_access_carry_into_the_next_draft` in `crates/thread_view/tests/thread_view.rs` tests what a pick does.
