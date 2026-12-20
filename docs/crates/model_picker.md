# model_picker

A harness's models in a popover card, for the composer and the settings.

- It shows the config fitted to the harness (`HarnessInfo::fit`) and reports the whole new config. Nothing shows for a harness without models.
- `switchable` lists every given harness's models; picking another's switches harness. `model_only` leaves out effort and fast mode and closes on a pick.
- `thread_view::init` calls its `init`.
