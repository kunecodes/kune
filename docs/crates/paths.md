# paths

Filesystem locations used by Kune. No dependencies.

## API

- `paths::home_dir() -> &'static Path` — Kune's data directory under the user's home. Computed once (`LazyLock`).
  - Debug builds: `~/.kune.dev`
  - Release builds: `~/.kune`

Panics if the OS reports no home directory.

## Conventions

- Add new locations here as functions returning `&'static Path`, derived from `home_dir()`, so dev and release data never mix.
- This crate only computes paths; it does not create directories.

## Status

Not yet used by `kune`.
