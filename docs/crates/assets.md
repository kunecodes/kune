# assets

Embeds files from `assets/` into the binary and serves them to GPUI as its `AssetSource`.

## API

- `assets::Assets` — implements `gpui::AssetSource`. Register it once: `application().with_assets(Assets)`.

Paths are relative to `assets/`, e.g. `svg().path("icons/window-close.svg")`.

## Notes

- Only `icons/**` is embedded (`rust-embed` `include`). Themes are embedded separately by the [`theme`](theme.md) crate with `include_str!`.
- Add icons with `bun scripts/icon.ts` (see AGENTS.md). Render them with [`ui::Icon`](ui.md), which generates an `IconName` per file.

## Dependencies

- `gpui`, `rust-embed`, `anyhow`
