# assets

Embeds the icons, file icons, fonts and sounds in `assets/` and serves them as GPUI's `AssetSource`. Themes are embedded by [`theme`](theme.md).

## Map

- `src/lib.rs`: `Assets`, `load_fonts`, and `file_icon`, the icon of a file or folder by its name.
- `src/symbols.rs`: `file_icon`'s lookups. Generated, don't edit.
- `assets/icons/`: UI icons, named in code by `ui::IconName`. `assets/file-icons/`: vendored [Symbols](https://github.com/miguelsolorio/vscode-symbols). `assets/fonts/`, `assets/sounds/`.
- `scripts/icon.ts`, `scripts/file-icons.ts`, `scripts/sounds.ts` make the files.

`file_icon` tries the whole name, then the longest extension (`.test.ts` before `.ts`), then falls back to a plain document. `AGENTS.md` has an icon of our own.

## Changing things

- **An icon**: `bun scripts/icon.ts [--flip] <icon>[=<file-name>]`. The next build generates its `IconName` variant (`crates/ui/build.rs`): `arrow-left.svg` is `IconName::ArrowLeft`. File names must start with a letter. Renaming or deleting one breaks its uses at compile time.
- **An icon of our own**: an SVG in `assets/icons/` with one color, since `Icon` tints it. Give it a size in numbers: usvg can't read `1em`, which is why `icon.ts` asks for `height=auto`.
- **A sound**: an entry in `events` in `scripts/sounds.ts`, then run it. A variant in `Sound` and its path in `Sound::path` (`crates/notifications/src/sound.rs`), and its arm in `Message::toast_kind`, then play it: from `message` for a thread's status, else with `Notifier::play`. See [`notifications`](notifications.md).
- **File icons**: `bun scripts/file-icons.ts <vscode-symbols checkout>` regenerates the SVGs and `symbols.rs`.

## Gotchas

- GPUI's SVG renderer loads two fonts by Zed's paths; `Assets::load` answers with Geist, for the text in [`mermaid`](mermaid.md) diagrams.
- Draw file icons with `img`, not `svg`, to keep their colors.
- The Geist fonts have their `ttfautohint` hinting removed: on Windows it flattens the curves at UI sizes. Remove it again when updating them (no `fpgm` / `cvt ` tables or glyph instructions, `gasp` at 15).

## Tests

`cargo test -p assets` for the lookups. `cargo test -p ui` checks that every `IconName` is embedded, `cargo test -p notifications` that every sound decodes.
