# model_picker

A harness's models in a popover card: the composer's model chip (see [thread_view](thread_view.md#model-picker)) and the settings dialog's model rows (see [settings_ui](settings_ui.md)).

## API

- `model_picker::init(cx)`: binds the card's keys. Call once at startup (`thread_view::init` does).
- `ModelPicker::new(id, harness_info, config)` (a `RenderOnce`, its state kept per `id`) shows the config fitted to the harness (`HarnessInfo::fit`), so a config with no pick shows what it will run: the default model at High. Nothing shows if the harness has no models (the `FakeHarness`).
  - `.on_change(|config, window, cx| ...)`: called with the whole new config (fitted) on each change.
  - `.switchable(harnesses, |harness_id, config, window, cx| ...)`: lists the models of every harness given (those with models; the current one among them, in the order given) and calls back with another harness and the config fitted to it when one of its models is picked: the effort, fast mode and access kept where it takes them. Without it, only the harness's own models.
  - `.radius(px)`: the default chip's corners (default 6px).
  - `.model_only(bool)`: just the model: no fast mode or effort rows, the chip leaves them out, and picking a model closes the card.
  - `.slim(bool)`: the slim chip instead of the default one.
  - `.placement(side, align)`: where the card opens (default `Top`, `End`).
  - `.trigger(|state: &TriggerState, cx| -> AnyElement)`: replaces the chip. `TriggerState` has the `harness`, the shown `model`, the fitted `config` and whether it's `open`. The picker adds the click and an anchor for outside clicks.
- `harness_mark(&HarnessId) -> Icon`: the harness's brand mark (`ui::harness_icon`), or a chat bubble.
- `effort_label(Effort) -> &'static str`: "Low", "Medium", "High", "Extra high", "Max".

## Behavior

- The chip: the harness's mark (Claude's, in its orange; a bolt instead while fast mode is on), the model's label in medium `text`, the effort muted, and a chevron; 13px, 28px tall, `hover` on hover.
- The slim chip shows the harness's mark (a bolt while fast mode is on), model label and effort with 6px between them and no chevron. Everything but the mark (in its brand color) `muted`, brightening to `text` with a `hover` background on hover (open: `text` and `hover`); 13px regular, 28px tall.
- Clicking the trigger opens a [`Popover`](ui.md#popover) 8px off: a 288px card.
  - Tabs (28px icon buttons) jump to the starred models (a filled star) or a harness's (its mark), with a tooltip; the lit one is the highlighted row's group. Hidden while searching or with only one group.
  - A search field ("Search models…", focused as it opens, and again on any press inside the card) over a rule; it filters by label, ID and harness name and resets the highlight to the first row.
  - The models, starred first (`settings.starred_models`, from any harness), then each harness's in its order: 28px rows with their harness's mark and the label; the highlighted row (pointer, or up / down / page up / page down in the search) also shows the description, 11px muted. The picked model is `hover`, the highlighted one `hover` at 50%. Seven rows show before it scrolls; it opens scrolled to the picked model (centred unless it's near the top), and the arrow keys scroll the highlight into view. "No models match" when the search finds none.
  - A star at each row's end, shown while the row is highlighted or the model is starred, toggles it (a synced setting, so starred models follow you).
  - Clicking a row or enter picks the model, keeping the effort and fast mode where the new model takes them; the card stays open so the effort can be set next (unless `model_only`).
  - Below a rule (not with `model_only`), the picked model's Fast mode row (Opus) and Reasoning row (models with efforts), each with its value and a chevron. Clicking one opens its choices in a 160px card to the card's left, level with the row: On / Off, or the efforts highest first (Max, Extra high, High, Medium, Low), the current one checked. A choice applies and closes it.
  - Escape, or a click outside the card, its side card and the trigger, closes it; focus goes back to where it was.

## Dependencies

- `gpui`
- [`protocol`](protocol.md), [`settings`](settings.md), [`theme`](theme.md), [`ui`](ui.md)
