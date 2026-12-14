# assets

Embeds files from `assets/` into the binary and serves them to GPUI as its `AssetSource`.

## API

- `assets::Assets` — implements `gpui::AssetSource`. Register it once: `application().with_assets(Assets)`.
- `Assets.load_fonts(cx)` — adds the embedded `fonts/*.ttf` (Geist, Geist Mono) to the text system. Call it at startup before opening windows.

Paths are relative to `assets/`, e.g. `svg().path("icons/window-close.svg")`.

## Notes

- Only `icons/**` and `fonts/*.ttf` are embedded (`rust-embed` `include`). Fonts are static Geist / Geist Mono TTFs (v1.10.0, Regular / Medium / SemiBold / Bold + italics) under the OFL (`assets/fonts/OFL.txt`). Themes are embedded separately by the [`theme`](theme.md) crate with `include_str!`.
- Add icons with `bun scripts/icon.ts` (see AGENTS.md). Render them with [`ui::Icon`](ui.md), which generates an `IconName` per file.

## Dependencies

- `gpui`, `rust-embed`, `anyhow`
