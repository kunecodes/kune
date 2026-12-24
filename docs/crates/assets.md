# assets

Embeds the icons, file icons, fonts and sounds in `assets/` and serves them as GPUI's `AssetSource`. Themes are embedded by [`theme`](theme.md).

## Map

- `src/lib.rs`: `Assets`, `load_fonts`, and `file_icon` and `folder_icon`, which give a `FileIcon`: an icon's paths for dark and light themes. Draw it with [`ui::FileIcon`](ui.md).
- `src/file_icons.rs`: `file_icon`'s lookups. Generated, don't edit.
- `assets/icons/`: UI icons, named in code by `ui::IconName`. `assets/file-icons/{dark,light}/`: vendored [Pierre icons](https://github.com/pierrecomputer/vscode-icons), generated. `assets/fonts/`, `assets/sounds/`.
- `scripts/icon.ts`, `scripts/file-icons.ts`, `scripts/sounds.ts` make the files.

`file_icon` tries the whole name, then the longest extension (`.test.ts` before `.ts`), then falls back to a plain document. Folders have one icon, closed or open, whatever their name. `NAMES` and `EXTENSIONS` in `scripts/file-icons.ts` fill in what Pierre has no icon for; `lock` and `license` are our own, in `scripts/file-icons/`.

## Changing things

- **An icon**: `bun scripts/icon.ts [--flip] <icon>[=<file-name>]`. The next build generates its `IconName` variant (`crates/ui/build.rs`): `arrow-left.svg` is `IconName::ArrowLeft`. File names must start with a letter. Renaming or deleting one breaks its uses at compile time.
- **An icon of our own**: an SVG in `assets/icons/` with one color, since `Icon` tints it. Give it a size in numbers: usvg can't read `1em`, which is why `icon.ts` asks for `height=auto`.
- **A sound**: an entry in `events` in `scripts/sounds.ts`, then run it. A variant in `Sound` and its path in `Sound::path` (`crates/notifications/src/sound.rs`), and its arm in `Message::toast_kind`, then play it: from `message` for a thread's status, else with `Notifier::play`. See [`notifications`](notifications.md).
- **File icons**: `bun scripts/file-icons.ts <pierrecomputer/vscode-icons checkout>` regenerates the SVGs and `file_icons.rs`. For a file type without one, add it to `NAMES` or `EXTENSIONS` there; a drawing of our own also goes in `EXTRA`, in `currentColor`.

## Gotchas

- GPUI's SVG renderer loads two fonts by Zed's paths; `Assets::load` answers with Geist, for the text in [`mermaid`](mermaid.md) diagrams.
- `ui::FileIcon` draws with `img`, not `svg`, to keep the colors.
- GPUI draws an `img` SVG at twice the size in its file, so `file-icons.ts` makes Pierre's 16px icons 24px. At 16 they'd blur on a 2x screen.
- The Geist fonts have their `ttfautohint` hinting removed: on Windows it flattens the curves at UI sizes. Remove it again when updating them (no `fpgm` / `cvt ` tables or glyph instructions, `gasp` at 15).

## Tests

`cargo test -p assets` for the lookups. `cargo test -p ui` checks that every `IconName` is embedded, `cargo test -p notifications` that every sound decodes.
