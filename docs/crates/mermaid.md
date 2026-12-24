# mermaid

Draws mermaid source as an SVG in the theme's colors, with [merman](https://github.com/Latias94/merman) (pure Rust, no browser). [`markdown`](markdown.md) finds the sources, [`thread_view`](thread_view.md) (`diagrams.rs`) and [`file_view`](file_view.md) (`preview.rs`) load and show them.

All in `src/lib.rs`: `render` is the entry, `draw` asks merman and rasterizes, `selection` turns a `Theme` into merman's, `readable` gives filled nodes a text color.

## Gotchas

- `render` blocks: call it in the background. The first call is slower, as it reads the system's fonts. `draw` does that before `TIMEOUT` starts: callers don't try a failed diagram again.
- An error is normal (agents write invalid mermaid); the caller shows the code instead.
- Text is measured by the same `SvgRenderer` that draws it, or labels wouldn't fit their boxes. It only knows the system's fonts and the two `Assets::load` passes off as Zed's: Geist, regular and semibold. There's no Geist Mono.
- merman has two renderers. The compact one is tried first, by asking for no output profile or pipeline, but it rejects much: in sequence diagrams alone `-x` and `-)` arrows, `actor`, `box`, `create` and `destroy`. merman then falls back to the parity one (its `parity-svg` feature), whose HTML labels GPUI can't draw, so `draw` asks for that again with `SvgPipeline::resvg_safe`. `look: handDrawn` would need `rough-svg` too and is an error.
- An SVG with an image is refused: usvg reads the path it names, and one like `\\host\share` would sign in to that host.
- `style` and `classDef` with a fill and no color get one in `readable`, since the theme's text can't be read on every fill.

## Tests

`cargo test -p mermaid` draws the common kinds in every theme.
