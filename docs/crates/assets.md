# assets

Embeds icons, file icons, fonts and sounds, and serves them as GPUI's `AssetSource`. Themes are embedded by [`theme`](theme.md).

- The Geist fonts have their `ttfautohint` hinting removed: on Windows it flattens the curves at UI sizes. Remove it again when updating them (no `fpgm` / `cvt ` tables or glyph instructions, `gasp` at 15).
- File icons are vendored [Symbols](https://github.com/miguelsolorio/vscode-symbols); `bun scripts/file-icons.ts <checkout>` regenerates them and the lookups. Draw them with `img`, not `svg`, to keep their colors.
