# paths

Filesystem locations used by Kune. No dependencies.

## API

- `paths::home_dir() -> &'static Path` — Kune's data directory. Computed once (`LazyLock`).
  - `KUNE_HOME`, if set and non-empty, is used as-is (in both debug and release builds).
  - Otherwise, debug builds: `~/.kune.dev`
  - Otherwise, release builds: `~/.kune`

Panics if `KUNE_HOME` is unset and the OS reports no home directory.

## Conventions

- Add new locations here as functions returning `&'static Path`, derived from `home_dir()`, so dev and release data never mix.
- This crate only computes paths; it does not create directories.

## Status

Not yet used by `kune`.
