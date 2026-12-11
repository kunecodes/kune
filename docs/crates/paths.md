# paths

Filesystem locations used by Kune. No dependencies.

## API

- `paths::home_dir() -> &'static Path` — Kune's data directory. Computed once (`LazyLock`).
  - `KUNE_HOME`, if set and non-empty, is used as-is (in both debug and release builds).
  - Otherwise, debug builds: `~/.kune.dev`
  - Otherwise, release builds: `~/.kune`

Panics if `KUNE_HOME` is unset and the OS reports no home directory.

- `paths::ensure_dirs() -> io::Result<()>` — creates Kune's directories (currently just `home_dir()`) if missing. Idempotent. `kune` calls it once at startup, before booting GPUI, and panics on error.

## Conventions

- Add new locations here as functions returning `&'static Path`, derived from `home_dir()`, so dev and release data never mix.
- Other functions only compute paths; only `ensure_dirs()` touches the filesystem. When a new location is a directory, add it to `ensure_dirs()`.
