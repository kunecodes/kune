# assets

Embeds files from `assets/` into the binary and serves them to GPUI as its `AssetSource`.

## API

- `assets::Assets` — implements `gpui::AssetSource`. Register it once: `application().with_assets(Assets)`.
- `Assets.load_fonts(cx)` — adds the embedded `fonts/*.ttf` (Geist, Geist Mono) to the text system. Call it at startup before opening windows.

Paths are relative to `assets/`, e.g. `svg().path("icons/window-close.svg")`.

## Notes

- `icons/**`, `file-icons/*`, `fonts/*.ttf` and `sounds/*.wav` are embedded (`rust-embed` `include`). Fonts are static Geist / Geist Mono TTFs (v1.10.0, Regular / Medium / SemiBold / Bold + italics) under the OFL (`assets/fonts/OFL.txt`), with their `ttfautohint` hinting removed: on Windows it snaps the letters to whole pixels, which flattens Geist's curves at UI sizes. When updating the fonts, remove it again (no `fpgm` / `cvt ` tables or glyph instructions, `gasp` at 15 for every size). Themes are embedded separately by the [`theme`](theme.md) crate with `include_str!`.
- `sounds/*.wav` are the notification sounds (see [`notifications`](notifications.md#sounds)); `bun scripts/sounds.ts` makes them.
- Add icons with `bun scripts/icon.ts` (see AGENTS.md). Render them with [`ui::Icon`](ui.md), which generates an `IconName` per file.

## File tree icons

`assets::file_icon(name, directory)` returns an embedded SVG path. Use GPUI's `img` to preserve the colors. Exact names take priority over compound extensions and then simple extensions. Files named `AGENTS.md` in any letter case use Kune's custom `agents.svg` robot icon. Folders use their own name mapping.

[Symbols](https://github.com/miguelsolorio/vscode-symbols/tree/a405d32cca082d838ad7739b6d0044dea9dbbb79) is vendored under `assets/file-icons` with its MIT license. Run `bun scripts/file-icons.ts <local vscode-symbols checkout>` to optimize the mapped icons with SVGO and regenerate the Rust lookups. No theme JSON is parsed at runtime.

## Dependencies

- `gpui`, `rust-embed`, `anyhow`
